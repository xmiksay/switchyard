//! The daemon's own variables an agent's CLI receives (Rozhodnutí 7/Q2: its operator's Claude
//! login and proxy), and what of them the run's output is masked against.

/// The daemon's own variables an agent's CLI receives (its operator's login and proxy).
pub const PASSTHROUGH: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
];

/// Of [`PASSTHROUGH`], the ones that are credentials.
pub(super) const SECRET_PASSTHROUGH: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// What of a passthrough value the run's output is masked against: a login whole; a proxy URL
/// carrying a credential whole and its password alone (as written and decoded), since the CLI
/// may print either.
pub(super) fn masked_values(key: &str, value: &str) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }
    if SECRET_PASSTHROUGH.contains(&key) {
        return vec![value.to_owned()];
    }
    if !matches!(key, "HTTPS_PROXY" | "HTTP_PROXY") || !value.contains('@') {
        return Vec::new();
    }
    let mut out = vec![value.to_owned()];
    if let Some(pw) = url::Url::parse(value)
        .ok()
        .as_ref()
        .and_then(|u| u.password())
    {
        let decoded = percent_encoding::percent_decode_str(pw).decode_utf8_lossy();
        out.push(pw.to_owned());
        if decoded != pw {
            out.push(decoded.into_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_password_is_masked_too() {
        let m = masked_values("HTTPS_PROXY", "http://u:pr%40xy-hunter2@proxy:3128");
        assert_eq!(
            m,
            [
                "http://u:pr%40xy-hunter2@proxy:3128",
                "pr%40xy-hunter2",
                "pr@xy-hunter2"
            ]
        );
        assert_eq!(masked_values("HTTP_PROXY", "u:hunter2@proxy:3128").len(), 1);
        assert!(masked_values("HTTPS_PROXY", "http://proxy:3128").is_empty());
        assert!(masked_values("NO_PROXY", "a@b").is_empty());
        assert_eq!(masked_values("ANTHROPIC_API_KEY", "sk-x"), ["sk-x"]);
        assert!(masked_values("ANTHROPIC_API_KEY", "").is_empty());
    }
}
