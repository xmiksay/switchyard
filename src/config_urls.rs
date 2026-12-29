//! URL checks shared by the configuration readers: TLS-or-loopback, no credentials in a URL that
//! is logged or `Debug`-printed ([`LoggedUrl`]), and redacting a database URL for a log line or
//! error context.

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

/// A URL setting that is logged and `Debug`-printed as it is — `SY_BASE_URL`, `SY_OIDC_ISSUER`,
/// a runner's `SY_RUNNER_SERVER` / `SY_K8S_SERVER_URL`, `SY_K8S_API_URL`. Only [`LoggedUrl::new`]
/// makes one, and it refuses `user:password@`, so holding one means there is no credential to
/// print. The error names only the variable, never the value. Any `@` anywhere is refused: a
/// password with an unencoded `/`, `?` or `#` hides its userinfo from a parser
/// (`https://u:12/pw@h` parses as host `u`, port 12, path `/pw@h`), every userinfo a parser does
/// find needs an `@` too, and an `@` has no legitimate use in a base, issuer, server or API URL.
#[derive(Clone, PartialEq, Eq)]
pub struct LoggedUrl(String);

impl LoggedUrl {
    pub fn new(key: &str, raw: impl Into<String>) -> Result<Self> {
        let raw = raw.into();
        if raw.contains('@') {
            bail!("{key} must not contain an `@` or carry credentials (user:password@)");
        }
        Ok(Self(raw))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for LoggedUrl {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for LoggedUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Debug for LoggedUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl PartialEq<&str> for LoggedUrl {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// A literal in a unit test; still refuses an `@`.
#[cfg(test)]
impl From<&str> for LoggedUrl {
    fn from(raw: &str) -> Self {
        Self::new("a test URL", raw).expect("a test URL without `@`")
    }
}

impl From<LoggedUrl> for String {
    fn from(u: LoggedUrl) -> String {
        u.0
    }
}

/// What [`redact_db_url`] prints for a value it cannot prove safe to show.
const NOT_A_URL: &str = "<not a URL, redacted>";

/// A database URL for a log line or error context, rebuilt only from parts that cannot hold a
/// secret: `scheme://`, the username (with `:***` when a password is present), host, port and
/// path. A query or fragment is never printed (libpq reads `password=` / `sslpassword=` from it,
/// and an unencoded `#` or `&` in such a password splits it): it shows as `?<redacted>`.
/// Fail-safe: a value that does not parse is replaced whole, and so is one with an `@` left
/// anywhere but the userinfo separator — that is a password with an unencoded `/`, `?` or `#`
/// the parser did not read as one (`postgres://u:12/ab@h` parses as port 12, path `/ab@h`).
/// A multi-host (`postgres://h1,h2/d`) or socket-directory DSN (`postgres:///d?host=/run`, a
/// `host=… password=…` keyword string) does not survive this and logs as `<not a URL, redacted>`
/// or without its query.
pub fn redact_db_url(raw: &str) -> String {
    let Ok(u) = url::Url::parse(raw) else {
        return NOT_A_URL.to_owned();
    };
    let stray_at = [Some(u.path()), u.query(), u.fragment()]
        .into_iter()
        .flatten()
        .any(|part| part.contains('@'));
    if stray_at {
        return format!("{}://<redacted>", u.scheme());
    }
    let Some(host) = u.host_str() else {
        return NOT_A_URL.to_owned();
    };
    let mut out = format!("{}://", u.scheme());
    if !u.username().is_empty() || u.password().is_some() {
        out.push_str(u.username());
        if u.password().is_some() {
            out.push_str(":***");
        }
        out.push('@');
    }
    out.push_str(host);
    if let Some(port) = u.port() {
        out.push_str(&format!(":{port}"));
    }
    out.push_str(u.path());
    if u.query().is_some() || u.fragment().is_some() {
        out.push_str("?<redacted>");
    }
    out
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
        assert_eq!(r, "postgres://h/d?<redacted>");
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
            "postgres://sy@db/sy?password=ab#hunter2",
            "postgres://sy@db/sy?password=ab&hunter2",
            "postgres://db/sy#hunter2",
        ] {
            let r = redact_db_url(raw);
            assert!(!r.contains("hunter2"), "{raw} -> {r}");
        }
        assert_eq!(
            redact_db_url("postgres://sy:a@hunter2@db/sy"),
            "postgres://sy:***@db/sy"
        );
        assert_eq!(
            redact_db_url("postgres://sy@db/sy?password=ab#hunter2"),
            "postgres://sy@db/sy?<redacted>"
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
        let err = LoggedUrl::new("SY_X", "https://u:hunter2@h/p").unwrap_err();
        assert!(!err.to_string().contains("hunter2"));
        assert!(LoggedUrl::new("SY_X", "https://u@h").is_err());
        let ok = LoggedUrl::new("SY_X", "https://h:8443/").unwrap();
        assert_eq!(
            (ok.as_str(), format!("{ok}"), format!("{ok:?}")),
            (
                "https://h:8443/",
                "https://h:8443/".to_owned(),
                "\"https://h:8443/\"".to_owned()
            )
        );
        // WHATWG parsing (what `url::Url` and so the connection uses) reads these as userinfo too.
        for raw in [
            "https:u:hunter2@h",
            "https:/u:hunter2@h",
            "https:\\\\u:hunter2@h",
        ] {
            let err = LoggedUrl::new("SY_X", raw).expect_err(raw);
            assert!(!format!("{err:#}").contains("hunter2"));
        }
    }

    #[test]
    fn any_at_sign_is_refused() {
        // A delimiter in the password hides it from the parser (`12` read as the port).
        for raw in [
            "https://u:pa/hunter2@h",
            "https://u:pa?hunter2@h",
            "https://u:pa#hunter2@h",
            "https:u:hunter2@h:99999",
            "https://h:99999/?q=a@b",
            "https://u:12/hunter2@h",
            "https://u:12?hunter2@h",
            "https://u:12#hunter2@h",
            "https://h/p?q=a@b",
        ] {
            let err = LoggedUrl::new("SY_X", raw).expect_err(raw);
            assert!(!format!("{err:#}").contains("hunter2"), "{raw}");
        }
        assert!(LoggedUrl::new("SY_X", "tools.example.com").is_ok());
        assert!(LoggedUrl::new("SY_X", "https://h:99999/").is_ok());
    }
}
