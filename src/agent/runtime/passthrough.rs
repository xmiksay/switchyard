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

/// A username shorter than this is not masked on its own: a common short name would mask every
/// occurrence in the run's output. The whole value is still masked.
const MIN_USER_CHARS: usize = 8;

/// The same floor for a password, lower because it is the secret: `px` would mask every `px` in
/// the output, but a 4-character password must not print.
const MIN_PASSWORD_CHARS: usize = 4;

/// What of a passthrough value the run's output is masked against: a login whole; any value
/// carrying an `@` (a proxy, `ANTHROPIC_BASE_URL`, `u:pw@proxy:3128` without a scheme) whole and
/// its username and password alone, since the CLI may print either: as the URL parser
/// normalises them (when it finds userinfo), as written (the text up to the last `@` — a
/// password with an unencoded `/`, `?` or `#` hides it from the parser), and each of those
/// percent-decoded. Over-masking is the safe side.
///
/// Trade-offs, on purpose (#35, #59):
/// - a password shorter than [`MIN_PASSWORD_CHARS`] (1–3 characters) is masked only inside the
///   whole value: masking `px` alone would turn every `px` of the output into `***`, and hiding
///   each field that holds it (as run inputs and the transcript do for a short scope variable)
///   would hide most of the transcript. A proxy password that short is not a secret worth the
///   name; use a real one;
/// - only these three spellings are masked. A program that re-encodes the userinfo its own way
///   (`%41` for an `A` the value wrote raw, lowercase `%2f` for `%2F`, `+` for a space) prints
///   a spelling that is not masked; there are too many to enumerate.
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
    let mut out = vec![value.to_owned()];
    let parsed = url::Url::parse(value)
        .ok()
        .filter(|u| !u.username().is_empty() || u.password().is_some());
    if let Some(u) = &parsed {
        push_part(&mut out, u.username(), MIN_USER_CHARS);
        if let Some(password) = u.password() {
            push_part(&mut out, password, MIN_PASSWORD_CHARS);
        }
    }
    let userinfo = userinfo
        .split_once("://")
        .map_or(userinfo, |(_, rest)| rest);
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(password)),
        None => (userinfo, None),
    };
    push_part(&mut out, user, MIN_USER_CHARS);
    if let Some(password) = password {
        push_part(&mut out, password, MIN_PASSWORD_CHARS);
    }
    out
}

/// Pushes `part` as written and, when valid UTF-8 and different, percent-decoded — each only when
/// at least `min` characters long and not pushed yet.
fn push_part(out: &mut Vec<String>, part: &str, min: usize) {
    let decoded = percent_encoding::percent_decode_str(part)
        .decode_utf8()
        .ok()
        .filter(|d| d != part);
    for p in std::iter::once(part).chain(decoded.as_deref()) {
        if p.chars().count() >= min && !out.iter().any(|o| o == p) {
            out.push(p.to_owned());
        }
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
        // A 4-character password is the secret and masked alone; a short username is not.
        assert_eq!(
            masked_values("HTTP_PROXY", "http://u:pxyz@proxy:3128"),
            ["http://u:pxyz@proxy:3128", "pxyz"]
        );
    }

    #[test]
    fn the_parsed_password_and_its_decoding_are_masked() {
        // The parser percent-encodes what the text left raw; both spellings are masked.
        assert_eq!(
            masked_values("HTTPS_PROXY", "http://u:p ss word@proxy"),
            ["http://u:p ss word@proxy", "p%20ss%20word", "p ss word"]
        );
        // Parses as host `u`, port 12, no userinfo: the textual cut still finds the password.
        assert_eq!(
            masked_values("HTTPS_PROXY", "https://u:12/hunter2@proxy"),
            ["https://u:12/hunter2@proxy", "12/hunter2"]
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

    /// #59: a password the parser re-encodes is masked as written too, not only as the parser
    /// and the decoder spell it.
    #[test]
    fn a_mixed_escape_password_is_masked_as_written_too() {
        assert_eq!(
            masked_values("HTTPS_PROXY", "http://u:p%41ss word@proxy"),
            [
                "http://u:p%41ss word@proxy",
                "p%41ss%20word",
                "pAss word",
                "p%41ss word"
            ]
        );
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
