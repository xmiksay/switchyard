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

/// A userinfo part shorter than this is not masked on its own: a password like `px` would mask
/// every `px` in the run's output. The whole value is still masked.
const MIN_PART_CHARS: usize = 8;

/// What of a passthrough value the run's output is masked against: a login whole; any value
/// carrying userinfo (a proxy, `ANTHROPIC_BASE_URL`, `u:pw@proxy:3128` without a scheme) whole and
/// its username and password alone (as written and, when that differs, decoded), since the CLI
/// may print either. Userinfo is read textually up to the last `@` — a password with an
/// unencoded `/`, `?` or `#` does not parse as a URL, and over-masking is the safe side.
pub(super) fn masked_values(key: &str, value: &str) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }
    if SECRET_PASSTHROUGH.contains(&key) {
        return vec![value.to_owned()];
    }
    let Some((userinfo, _)) = value.rsplit_once('@') else {
        return Vec::new();
    };
    let userinfo = userinfo
        .split_once("://")
        .map_or(userinfo, |(_, rest)| rest);
    let mut out = vec![value.to_owned()];
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(password)),
        None => (userinfo, None),
    };
    for part in std::iter::once(user).chain(password) {
        push_part(&mut out, part);
        if let Ok(decoded) = percent_encoding::percent_decode_str(part).decode_utf8()
            && decoded != part
        {
            push_part(&mut out, &decoded);
        }
    }
    out
}

fn push_part(out: &mut Vec<String>, part: &str) {
    if part.chars().count() >= MIN_PART_CHARS {
        out.push(part.to_owned());
    }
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
        assert!(masked_values("HTTPS_PROXY", "http://proxy:3128").is_empty());
        assert_eq!(masked_values("ANTHROPIC_API_KEY", "sk-x"), ["sk-x"]);
        assert!(masked_values("ANTHROPIC_API_KEY", "").is_empty());
    }

    #[test]
    fn a_short_part_is_masked_only_within_the_whole_value() {
        assert_eq!(
            masked_values("HTTP_PROXY", "http://u:px@proxy:3128"),
            ["http://u:px@proxy:3128"]
        );
    }

    #[test]
    fn any_value_with_userinfo_is_masked_with_its_parts() {
        assert_eq!(
            masked_values("HTTP_PROXY", "proxyuser:hunter2-long@proxy:3128"),
            [
                "proxyuser:hunter2-long@proxy:3128",
                "proxyuser",
                "hunter2-long"
            ]
        );
        assert_eq!(
            masked_values(
                "ANTHROPIC_BASE_URL",
                "https://gateway:hunter2/x?y#z@gw.example.com"
            ),
            [
                "https://gateway:hunter2/x?y#z@gw.example.com",
                "hunter2/x?y#z"
            ]
        );
        // Strictly safer than before: an `@` anywhere masks the value whole.
        assert_eq!(masked_values("NO_PROXY", "a@b"), ["a@b"]);
    }

    #[test]
    fn only_a_valid_utf8_decoding_that_differs_is_added() {
        assert_eq!(
            masked_values("HTTPS_PROXY", "http://u:hunter2%FF@proxy"),
            ["http://u:hunter2%FF@proxy", "hunter2%FF"]
        );
        assert_eq!(
            masked_values("HTTPS_PROXY", "http://u:hunter2-plain@proxy"),
            ["http://u:hunter2-plain@proxy", "hunter2-plain"]
        );
    }
}
