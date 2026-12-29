//! URL checks shared by the configuration readers: TLS-or-loopback, no credentials in a URL that
//! is logged or `Debug`-printed, and redacting a database URL for a log line or error context.

use anyhow::{Result, bail};

/// True for an `https` URL, or a plain `http` one to a loopback host (`localhost`,
/// `127.0.0.0/8`, `::1`) — the test IdP and local development.
pub fn is_tls_or_loopback(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw) else {
        return false;
    };
    match u.scheme() {
        "https" => true,
        "http" => match u.host() {
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// Refuses a URL carrying `user:password@`: the settings this guards are plain `String`/`Url`
/// fields, logged and `Debug`-printed, so a credential in one would be printed with it. The error
/// names only the variable, never the value. Judged by the WHATWG parse the connection itself
/// uses (it reads `https:u:pw@h` and `https:/u:pw@h` as userinfo too); the textual check is only
/// the fallback for a value that does not parse at all.
pub(crate) fn refuse_userinfo(key: &str, raw: &str) -> Result<()> {
    let has_userinfo = match url::Url::parse(raw) {
        Ok(u) => !u.username().is_empty() || u.password().is_some(),
        Err(_) => raw.split_once("://").is_some_and(|(_, rest)| {
            rest.split(['/', '?', '#'])
                .next()
                .unwrap_or_default()
                .contains('@')
        }),
    };
    if has_userinfo {
        bail!("{key} must not carry credentials (user:password@)");
    }
    Ok(())
}

/// Replace the password of a URL (`scheme://user:password@…`, and a `password=` query parameter,
/// which libpq also reads) with `***`. Anything that does not look like a URL is replaced whole:
/// guessing at its structure risks printing the very thing we are hiding.
pub fn redact_db_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "<not a URL, redacted>".to_owned();
    };
    // Credentials live only in the authority (up to the first `/`, `?` or `#`), so an `@` in the
    // query is not one; within it the last `@`, so a password with an unencoded `@` is redacted
    // whole, not cut at its `@`.
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let authority = match authority.rsplit_once('@') {
        Some((creds, host)) => match creds.split_once(':') {
            Some((user, _)) => format!("{user}:***@{host}"),
            None => format!("{creds}@{host}"),
        },
        None => authority.to_owned(),
    };
    format!(
        "{scheme}://{}",
        redact_query_password(&format!("{authority}{tail}"))
    )
}

fn redact_query_password(s: &str) -> String {
    let Some((head, query)) = s.split_once('?') else {
        return s.to_owned();
    };
    let params: Vec<String> = query
        .split('&')
        .map(|p| match p.split_once('=') {
            Some((k, _)) if k.eq_ignore_ascii_case("password") => format!("{k}=***"),
            _ => p.to_owned(),
        })
        .collect();
    format!("{head}?{}", params.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_url_password_is_redacted() {
        assert_eq!(
            redact_db_url("postgres://u:hunter2@h:5432/d"),
            "postgres://u:***@h:5432/d"
        );
        assert_eq!(redact_db_url("postgres://h:5432/d"), "postgres://h:5432/d");
        assert_eq!(redact_db_url("not a url"), "<not a URL, redacted>");
    }

    #[test]
    fn an_at_sign_in_the_password_and_a_query_password_are_redacted() {
        let r = redact_db_url("postgres://u:p@ss@h/d");
        assert_eq!(r, "postgres://u:***@h/d");
        let r = redact_db_url("postgres://h/d?sslmode=require&password=hunter2");
        assert_eq!(r, "postgres://h/d?sslmode=require&password=***");
        assert!(!redact_db_url("postgres://u:hunter2@h/d?PASSWORD=hunter2").contains("hunter2"));
    }

    #[test]
    fn an_at_sign_in_the_query_is_not_a_credential_separator() {
        assert_eq!(
            redact_db_url("postgres://sy:pw@db/sy?application_name=a@b"),
            "postgres://sy:***@db/sy?application_name=a@b"
        );
        assert_eq!(
            redact_db_url("postgres://db/sy?application_name=a@b"),
            "postgres://db/sy?application_name=a@b"
        );
    }

    #[test]
    fn tls_or_loopback() {
        assert!(is_tls_or_loopback("https://idp.example.com/token"));
        assert!(is_tls_or_loopback("http://127.0.0.2/token"));
        assert!(!is_tls_or_loopback("http://idp.example.com/token"));
        assert!(!is_tls_or_loopback("http://localhost.evil.com/token"));
        assert!(!is_tls_or_loopback("ftp://idp.example.com"));
        assert!(!is_tls_or_loopback("not a url"));
    }

    #[test]
    fn userinfo_is_refused_without_echoing_it() {
        let err = refuse_userinfo("SY_X", "https://u:hunter2@h/p").unwrap_err();
        assert!(!err.to_string().contains("hunter2"));
        assert!(refuse_userinfo("SY_X", "https://u@h").is_err());
        assert!(refuse_userinfo("SY_X", "https://h/p?q=a@b").is_ok());
        assert!(refuse_userinfo("SY_X", "https://h:8443/").is_ok());
        // WHATWG parsing (what `url::Url` and so the connection uses) reads these as userinfo too.
        for raw in [
            "https:u:hunter2@h",
            "https:/u:hunter2@h",
            "https:\\\\u:hunter2@h",
        ] {
            let err = refuse_userinfo("SY_X", raw).expect_err(raw);
            assert!(!format!("{err:#}").contains("hunter2"));
        }
    }
}
