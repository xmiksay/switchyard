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
/// uses (it reads `https:u:pw@h` and `https:/u:pw@h` as userinfo too). A value that does not parse
/// is refused if it holds an `@` anywhere: a password with an unencoded `/`, `?` or `#` is exactly
/// what breaks the parse (`https://u:pa/ss@h` reads `pa` as the port), so no textual guess at
/// where its authority ends can be trusted. Without an `@` it carries no userinfo either way.
pub(crate) fn refuse_userinfo(key: &str, raw: &str) -> Result<()> {
    let has_userinfo = match url::Url::parse(raw) {
        Ok(u) => !u.username().is_empty() || u.password().is_some(),
        Err(_) => raw.contains('@'),
    };
    if has_userinfo {
        bail!("{key} must not carry credentials (user:password@)");
    }
    Ok(())
}

/// What [`redact_db_url`] prints for a value it cannot prove safe to show.
const NOT_A_URL: &str = "<not a URL, redacted>";

/// Query parameters libpq reads a secret from.
const SECRET_PARAMS: &[&str] = &["password", "sslpassword"];

/// A database URL for a log line or error context: the password (`scheme://user:password@…`, and
/// the `password=` / `sslpassword=` query parameters libpq also reads) replaced with `***`.
/// Fail-safe: a value that does not parse is replaced whole, and so is one with an `@` left
/// anywhere but the userinfo separator — that is a password with an unencoded `/`, `?` or `#`
/// the parser did not read as one (`postgres://u:12/ab@h` parses as port 12, path `/ab@h`).
pub fn redact_db_url(raw: &str) -> String {
    let Ok(mut u) = url::Url::parse(raw) else {
        return NOT_A_URL.to_owned();
    };
    let stray_at = [Some(u.path()), u.query(), u.fragment()]
        .into_iter()
        .flatten()
        .any(|part| part.contains('@'));
    if stray_at {
        return format!("{}://<redacted>", u.scheme());
    }
    if u.password().is_some() && u.set_password(Some("***")).is_err() {
        return NOT_A_URL.to_owned();
    }
    if let Some(query) = u.query().map(redact_query) {
        u.set_query(Some(&query));
    }
    u.into()
}

/// `query` with the value of every [`SECRET_PARAMS`] key (matched case-insensitively, also when
/// percent-encoded) replaced by `***`.
fn redact_query(query: &str) -> String {
    query
        .split('&')
        .map(|p| match p.split_once('=') {
            Some((k, _)) if is_secret_param(k) => format!("{k}=***"),
            _ => p.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn is_secret_param(key: &str) -> bool {
    let key = percent_encoding::percent_decode_str(key).decode_utf8_lossy();
    SECRET_PARAMS.iter().any(|s| key.eq_ignore_ascii_case(s))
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
    fn an_at_sign_outside_the_userinfo_redacts_the_whole_url() {
        // It may be the separator of a password the parser cut short, so nothing past the scheme
        // is shown — also for a harmless `@` in a query parameter (strictly safer than before).
        assert_eq!(
            redact_db_url("postgres://sy:pw@db/sy?application_name=a@b"),
            "postgres://<redacted>"
        );
        assert_eq!(
            redact_db_url("postgres://db/sy?application_name=a@b"),
            "postgres://<redacted>"
        );
    }

    #[test]
    fn a_password_with_an_unencoded_delimiter_never_prints() {
        for raw in [
            "postgres://sy:ab/cd+hunter2@db/sy",
            "postgres://sy:ab?cd+hunter2@db/sy",
            "postgres://sy:ab#cd+hunter2@db/sy",
            "postgres://sy:12/hunter2@db/sy",
            "postgres://sy:12?hunter2@db/sy",
            "postgres://sy:12#hunter2@db/sy",
            "postgres://sy:12?x=hunter2@db/sy",
            "postgres://sy:a@hunter2@db/sy",
            "postgres:sy:hunter2@db/sy",
            "postgres://db/sy?sslpassword=hunter2",
            "postgres://db/sy?Pass%77ord=hunter2",
            "host=db user=sy password=hunter2",
        ] {
            let r = redact_db_url(raw);
            assert!(!r.contains("hunter2"), "{raw} -> {r}");
        }
        assert_eq!(
            redact_db_url("postgres://sy:a@hunter2@db/sy"),
            "postgres://sy:***@db/sy"
        );
        assert_eq!(
            redact_db_url("postgres://db/sy?sslmode=require&sslpassword=x"),
            "postgres://db/sy?sslmode=require&sslpassword=***"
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

    #[test]
    fn an_unparseable_value_with_an_at_sign_is_refused() {
        // A delimiter in the password breaks the parse (`pa` read as the port); no text guess.
        for raw in [
            "https://u:pa/hunter2@h",
            "https://u:pa?hunter2@h",
            "https://u:pa#hunter2@h",
            "https:u:hunter2@h:99999",
            "https://h:99999/?q=a@b",
        ] {
            let err = refuse_userinfo("SY_X", raw).expect_err(raw);
            assert!(!format!("{err:#}").contains("hunter2"), "{raw}");
        }
        assert!(refuse_userinfo("SY_X", "tools.example.com").is_ok());
        assert!(refuse_userinfo("SY_X", "https://h:99999/").is_ok());
    }
}
