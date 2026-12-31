//! A process's output as the run records and returns it: bounded while it is read, then masked
//! and cut (R4/T3). The order is what keeps a secret from leaking: a reader keeps `max + longest
//! secret` bytes (and drains the rest, so the process never blocks on a full pipe), every
//! occurrence of a secret in what was kept is found, and the cut at `max` is made in the
//! *original* byte positions — an occurrence that starts before the cut is replaced whole, even
//! when it ends past it, so not even a prefix of a secret survives the cut.
//!
//! Every secret is masked in both its [`forms`]: as it is, and as a JSON string writes it — a
//! secret holding a `"`, a `\`, a newline or another control character appears only escaped in
//! a line of JSON (an agent's stream, a `$SY_RESULT`), and a text-level mask must still find it.
//!
//! Only a [maskable](is_maskable) secret is masked (#72): one of at least [`MIN_MASKED_BYTES`]
//! that is no number. `***` in place of a short one or a number would turn every `443` or `1` of
//! the output into `***` and, inside text whose rest the reader knows, spell the value out — so
//! such a value is not treated as a secret at all, and saving one warns (`/api/vars`).

use serde::Serialize;

/// What masking writes in place of a secret.
pub const MASK: &str = "***";

/// A stream as read: the first `keep` bytes and how many there were in all.
#[derive(Debug, Default, Clone)]
pub struct Captured {
    pub kept: Vec<u8>,
    pub total: u64,
}

impl Captured {
    /// How many bytes a reader must keep for `max` bytes of output with `secrets` masked.
    pub fn keep_for(max: usize, secrets: &[impl AsRef<[u8]>]) -> usize {
        let longest = secrets.iter().flat_map(|s| forms(s.as_ref()));
        max + longest.map(|f| f.len()).max().unwrap_or(0)
    }

    /// Appends a chunk, keeping at most `keep` bytes.
    pub fn push(&mut self, chunk: &[u8], keep: usize) {
        self.total += chunk.len() as u64;
        let room = keep.saturating_sub(self.kept.len());
        self.kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
}

/// A stream ready to record: masked, cut to `max` bytes, lossy UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Output {
    pub text: String,
    /// Bytes the process wrote in all.
    pub bytes: u64,
    /// More than `max` bytes were written; `text` holds the start.
    pub truncated: bool,
}

/// Masks every occurrence of every [maskable](is_maskable) secret in `captured` and cuts it to
/// `max` bytes.
pub fn finish(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    let data = &captured.kept;
    let mut covered = vec![false; data.len()];
    for secret in secrets.iter().flat_map(|s| forms(s.as_ref())) {
        for start in occurrences(data, &secret) {
            covered[start..start + secret.len()].fill(true);
        }
    }
    let mut out = Vec::with_capacity(data.len().min(max));
    let mut i = 0;
    while i < data.len() && i < max {
        if covered[i] {
            out.extend_from_slice(MASK.as_bytes());
            while i < data.len() && covered[i] {
                i += 1;
            }
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    Output {
        text: String::from_utf8_lossy(&out).into_owned(),
        bytes: captured.total,
        truncated: captured.total > max as u64,
    }
}

/// The fewest bytes a masked secret has (#72): a shorter value is never masked.
pub const MIN_MASKED_BYTES: usize = 8;

/// Why masking does not find a value (#72).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unmasked {
    /// Under [`MIN_MASKED_BYTES`].
    TooShort,
    /// The exact text, whole, is a JSON number.
    Number,
}

/// Why masking does not find `value` in output (#72), `None` when it does — the one rule every
/// masker follows, on the runner and on the server: at least [`MIN_MASKED_BYTES`] long and not a
/// number (the exact text, with no surrounding whitespace, is a JSON number: `443`, `3.14`,
/// `12345678`; `012345678`, `+1234567` or ` 12345678` are none). Neither is masked anywhere —
/// not in output, the agent's transcript, `structured_output` or a run's inputs.
pub fn unmasked_reason(value: &[u8]) -> Option<Unmasked> {
    if value.len() < MIN_MASKED_BYTES {
        return Some(Unmasked::TooShort);
    }
    // `serde_json` skips whitespace around a number; the rule is about the exact text.
    let padded = value
        .first()
        .zip(value.last())
        .is_some_and(|(a, z)| a.is_ascii_whitespace() || z.is_ascii_whitespace());
    let number = !padded && serde_json::from_slice::<serde_json::Number>(value).is_ok();
    number.then_some(Unmasked::Number)
}

/// Whether masking finds `value` in output: no [`unmasked_reason`].
pub fn is_maskable(value: &[u8]) -> bool {
    unmasked_reason(value).is_none()
}

/// A [maskable](is_maskable) secret's forms: as it is and, when JSON writes it differently, as it
/// appears between a JSON string's quotes (`serde_json::to_string`; JavaScript's
/// `JSON.stringify` escapes the same characters). Any other secret has none.
pub fn forms(secret: &[u8]) -> Vec<Vec<u8>> {
    if !is_maskable(secret) {
        return Vec::new();
    }
    let mut out = vec![secret.to_vec()];
    if let Ok(text) = std::str::from_utf8(secret)
        && let Ok(quoted) = serde_json::to_string(text)
    {
        let escaped = &quoted.as_bytes()[1..quoted.len() - 1];
        if escaped != secret {
            out.push(escaped.to_vec());
        }
    }
    out
}

/// Where `needle` (non-empty) starts in `data`, every occurrence, overlapping ones too.
pub(crate) fn occurrences<'a>(
    data: &'a [u8],
    needle: &'a [u8],
) -> impl Iterator<Item = usize> + 'a {
    data.windows(needle.len().max(1))
        .enumerate()
        .filter(move |(_, w)| !needle.is_empty() && *w == needle)
        .map(|(i, _)| i)
}

/// One live output line ready to show: masked, then cut at `max` bytes (positions in `line`)
/// with `…` — masking first, so a secret straddling the cut never leaves a prefix behind (I4).
/// A runner cuts at [`crate::exec::MAX_LINE_BYTES`]; the server re-masks what it receives with
/// [`crate::exec::MAX_RECEIVED_LINE_BYTES`], so a runner's cut line passes unchanged.
pub fn mask_line(line: &str, max: usize, secrets: &[impl AsRef<[u8]>]) -> String {
    let captured = Captured {
        kept: line.as_bytes().to_vec(),
        total: line.len() as u64,
    };
    let out = finish(&captured, max, secrets);
    let mut text = out.text;
    if out.truncated {
        // A byte cut may split a character: drop the replacement char it leaves.
        if !line.is_char_boundary(max) && text.ends_with('\u{FFFD}') {
            text.pop();
        }
        text.push('…');
    }
    text
}

/// Masks every secret in one piece of text, with no cut.
pub fn mask_text(text: &str, secrets: &[impl AsRef<[u8]>]) -> String {
    let mut c = Captured::default();
    c.push(text.as_bytes(), usize::MAX);
    finish(&c, usize::MAX, secrets).text
}

pub use super::output_json::{finish_json, mask_json, masked_json, masked_value};

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(data: &[u8], keep: usize) -> Captured {
        let mut c = Captured::default();
        for chunk in data.chunks(7) {
            c.push(chunk, keep);
        }
        c
    }

    #[test]
    fn masks_every_occurrence_and_keeps_the_rest() {
        let out = finish(&cap(b"a TOKEN-42 b TOKEN-42", 100), 100, &["TOKEN-42"]);
        assert_eq!(out.text, "a *** b ***");
        assert!(!out.truncated);
        assert_eq!(out.bytes, 21);
    }

    #[test]
    fn a_secret_across_the_cut_leaves_no_prefix() {
        let secret = "SECRETVALUE";
        for cut in 1..40 {
            let data = format!("{}{secret}{}", "x".repeat(cut), "y".repeat(50));
            for max in cut + 1..cut + secret.len() {
                let keep = Captured::keep_for(max, &[secret]);
                let out = finish(&cap(data.as_bytes(), keep), max, &[secret]);
                assert!(out.truncated);
                assert_eq!(out.text, format!("{}{MASK}", "x".repeat(cut)), "max {max}");
            }
        }
    }

    #[test]
    fn a_shrinking_mask_never_pulls_later_bytes_in() {
        // Masking shortens the text; the cut is still made in original positions, so the
        // partially kept second secret past the cut never shows up.
        let s = "S".repeat(20);
        let data = format!("{s}abcde{s}");
        let max = 10;
        let keep = Captured::keep_for(max, &[&s]);
        let out = finish(&cap(data.as_bytes(), keep), max, &[&s]);
        assert_eq!(out.text, MASK);
    }

    #[test]
    fn overflow_is_counted_and_flagged() {
        let data = vec![b'z'; 10_000];
        let out = finish(&cap(&data, 100), 64, &[] as &[&str]);
        assert_eq!(out.text.len(), 64);
        assert_eq!(out.bytes, 10_000);
        assert!(out.truncated);
    }

    #[test]
    fn a_line_is_masked_whole() {
        assert_eq!(mask_text("tok=SECRET-1!", &["SECRET-1"]), "tok=***!");
    }

    #[test]
    fn a_live_line_is_masked_then_cut_and_passes_the_server_unchanged() {
        use crate::exec::{MAX_LINE_BYTES as MAX, MAX_RECEIVED_LINE_BYTES};
        let line = format!("{}SECRET-1{}", "x".repeat(MAX - 2), "y".repeat(10));
        let shown = mask_line(&line, MAX, &["SECRET-1"]);
        assert_eq!(shown, format!("{}***…", "x".repeat(MAX - 2)));
        let again = mask_line(&shown, MAX_RECEIVED_LINE_BYTES, &["SECRET-1"]);
        assert_eq!(again, shown);
        // The longest a runner's line gets: a secret starting at the last byte kept.
        let line = format!("{}SECRET-1", "x".repeat(MAX - 1));
        let shown = mask_line(&line, MAX, &["SECRET-1"]);
        assert_eq!(shown.len(), MAX_RECEIVED_LINE_BYTES);
        assert_eq!(
            mask_line(&shown, MAX_RECEIVED_LINE_BYTES, &["SECRET-1"]),
            shown
        );
        assert_eq!(mask_line("short", MAX, &["SECRET-1"]), "short");
        // A cut inside a multi-byte character leaves no replacement character behind.
        let wide = format!("{}é", "x".repeat(MAX - 1));
        let cut = mask_line(&wide, MAX, &[] as &[&str]);
        assert_eq!(cut, format!("{}…", "x".repeat(MAX - 1)));
    }

    #[test]
    fn a_short_value_or_a_number_is_never_masked() {
        for value in [
            "",
            "pw42",
            "1234567",
            "443",
            "3.14",
            "12345678",
            "-1.5e10",
            "1.50000000",
        ] {
            assert!(!is_maskable(value.as_bytes()), "{value}");
            assert!(forms(value.as_bytes()).is_empty(), "{value}");
            assert_eq!(
                mask_text(&format!("a {value} b"), &[value]),
                format!("a {value} b")
            );
        }
        // Eight bytes and no number: masked as it always was.
        for value in [
            "hunter-2",
            "01234567",
            "12345678a",
            "+1234567",
            " 12345678",
            "12345678\n",
        ] {
            assert!(is_maskable(value.as_bytes()), "{value}");
            assert_eq!(mask_text(&format!("a {value} b"), &[value]), "a *** b");
        }
        assert_eq!(Captured::keep_for(10, &["443", "pw"]), 10);
        assert_eq!(unmasked_reason(b"1234567"), Some(Unmasked::TooShort));
        assert_eq!(unmasked_reason(b"12345678"), Some(Unmasked::Number));
        assert_eq!(unmasked_reason(b" 12345678"), None);
        assert_eq!(unmasked_reason(b"12345678\n"), None);
    }

    #[test]
    fn a_secret_is_masked_as_json_writes_it_too() {
        let pem = "-----BEGIN KEY-----\nabc\\def\n-----END KEY-----";
        assert_eq!(forms(pem.as_bytes()).len(), 2);
        assert_eq!(forms(b"plain-text"), [b"plain-text".to_vec()]);
        assert!(forms(b"").is_empty());
        let line = serde_json::json!({"text": format!("key {pem} end")}).to_string();
        assert_eq!(mask_text(&line, &[pem]), r#"{"text":"key *** end"}"#);
        // A command printing JSON: its live line, as runner and server mask it.
        let quoted = serde_json::json!({"q": "say \"hi\" there"}).to_string();
        let shown = mask_line(&quoted, crate::exec::MAX_LINE_BYTES, &["say \"hi\" there"]);
        assert_eq!(shown, r#"{"q":"***"}"#);
        assert_eq!(
            mask_line(&line, crate::exec::MAX_RECEIVED_LINE_BYTES, &[pem]),
            r#"{"text":"key *** end"}"#
        );
        // The reader keeps room for the longer, escaped form.
        assert_eq!(Captured::keep_for(10, &["abcd\"efg"]), 19);
    }

    #[test]
    fn overlapping_secrets_mask_as_one_run() {
        let out = finish(&cap(b"[abcdefghijkl]", 100), 100, &["abcdefgh", "efghijkl"]);
        assert_eq!(out.text, "[***]");
    }
}
