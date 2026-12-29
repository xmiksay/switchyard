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

/// Masks every occurrence of every (non-empty) secret in `captured` and cuts it to `max` bytes.
/// An occurrence lying wholly inside a [`CONTAINS_SECRET`] marker is left alone: the marker is
/// constant text, and a short secret masked inside it (`*** (contains a sec***)`) would spell
/// that secret out — the oracle the marker exists to avoid (the server masks a runner's lines
/// again).
pub fn finish(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    let data = &captured.kept;
    let marker = CONTAINS_SECRET.as_bytes();
    // Most output holds no marker: skip the scan for one unless its start is there.
    let markers: Vec<usize> = if occurrences(data, b"*** (").next().is_some() {
        occurrences(data, marker).collect()
    } else {
        Vec::new()
    };
    let in_marker = |start: usize, len: usize| {
        markers
            .iter()
            .any(|&m| m <= start && start + len <= m + marker.len())
    };
    let mut covered = vec![false; data.len()];
    for secret in secrets.iter().flat_map(|s| forms(s.as_ref())) {
        for start in occurrences(data, &secret) {
            if !in_marker(start, secret.len()) {
                covered[start..start + secret.len()].fill(true);
            }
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

/// A (non-empty) secret's forms: as it is and, when JSON writes it differently, as it appears
/// between a JSON string's quotes (`serde_json::to_string`; JavaScript's `JSON.stringify`
/// escapes the same characters). An empty secret has none.
pub fn forms(secret: &[u8]) -> Vec<Vec<u8>> {
    if secret.is_empty() {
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

pub use super::output_json::{
    finish_json, mask_json, mask_scalars, masked_json, masked_value, quote_scalars,
};

/// A secret shorter than this is never masked as a substring: `***` in the middle of text whose
/// rest the reader knows (a template, a param they chose, a file the agent read back) would spell
/// it out. A free-text field holding one is replaced whole by [`CONTAINS_SECRET`] instead —
/// the run's inputs (`runtime::run_inputs`) and the agent's transcript
/// (`agent::runtime::stream_scrub::scrub_line`).
pub const SHORT_SECRET_BYTES: usize = 8;
/// A free-text field holding a short secret, in place of its text.
pub const CONTAINS_SECRET: &str = "*** (contains a secret)";

/// A run's secrets split at [`SHORT_SECRET_BYTES`] (by their own length): long ones masked where
/// they occur, short ones hiding the field they are in — each in both its [`forms`].
pub struct Scrub {
    long: Vec<Vec<u8>>,
    short: Vec<Vec<u8>>,
}

impl Scrub {
    pub fn new<S: AsRef<[u8]>>(secrets: impl IntoIterator<Item = S>) -> Self {
        let (long, short): (Vec<_>, Vec<_>) = secrets
            .into_iter()
            .map(|s| s.as_ref().to_vec())
            .partition(|s| s.len() >= SHORT_SECRET_BYTES);
        let forms_of = |list: Vec<Vec<u8>>| list.iter().flat_map(|s| forms(s)).collect();
        Self {
            long: forms_of(long),
            short: forms_of(short),
        }
    }

    /// `text` with every long secret masked in place.
    pub fn mask_long(&self, text: &str) -> String {
        mask_text(text, &self.long)
    }

    /// `text` with every short secret masked in place — only for what is no free-text field
    /// (a structural value of a line, where hiding a field would break its shape).
    pub fn mask_short(&self, text: &str) -> String {
        mask_text(text, &self.short)
    }

    /// `text` with each number or literal a short secret touches made a string of its own text
    /// ([`quote_scalars`]), so that parsing it keeps that secret where masking finds it.
    pub fn quote_short(&self, text: &str) -> String {
        quote_scalars(text, &self.short)
    }

    /// `text` with each number or literal a short secret touches replaced whole by `"***"`
    /// ([`mask_scalars`]).
    pub fn mask_short_scalars(&self, text: &str) -> String {
        mask_scalars(text, &self.short)
    }

    /// Whether `text` holds a short secret.
    pub fn has_short(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        self.short
            .iter()
            .any(|s| occurrences(bytes, s).next().is_some())
    }

    /// One free-text field: long secrets masked, `None` when a short one is in it (show
    /// [`CONTAINS_SECRET`] in its place).
    pub fn field(&self, text: &str) -> Option<String> {
        let masked = self.mask_long(text);
        (!self.has_short(&masked)).then_some(masked)
    }
}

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
        let out = finish(&cap(b"a TOKEN b TOKEN", 100), 100, &["TOKEN"]);
        assert_eq!(out.text, "a *** b ***");
        assert!(!out.truncated);
        assert_eq!(out.bytes, 15);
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
        assert_eq!(mask_text("tok=SECRET!", &["SECRET"]), "tok=***!");
    }

    #[test]
    fn a_live_line_is_masked_then_cut_and_passes_the_server_unchanged() {
        use crate::exec::{MAX_LINE_BYTES as MAX, MAX_RECEIVED_LINE_BYTES};
        let line = format!("{}SECRET{}", "x".repeat(MAX - 2), "y".repeat(10));
        let shown = mask_line(&line, MAX, &["SECRET"]);
        assert_eq!(shown, format!("{}***…", "x".repeat(MAX - 2)));
        let again = mask_line(&shown, MAX_RECEIVED_LINE_BYTES, &["SECRET"]);
        assert_eq!(again, shown);
        assert_eq!(mask_line("short", MAX, &["SECRET"]), "short");
        // Worst case for a runner's masks: every byte a one-byte secret.
        let ones = mask_line(&"ab".repeat(MAX), MAX, &["a"]);
        assert_eq!(mask_line(&ones, MAX_RECEIVED_LINE_BYTES, &["a"]), ones);
        // A cut inside a multi-byte character leaves no replacement character behind.
        let wide = format!("{}é", "x".repeat(MAX - 1));
        let cut = mask_line(&wide, MAX, &[] as &[&str]);
        assert_eq!(cut, format!("{}…", "x".repeat(MAX - 1)));
    }

    #[test]
    fn a_scrub_masks_long_secrets_and_hides_a_field_with_a_short_one() {
        let s = Scrub::new(["LONGSECRET", "px", ""]);
        assert_eq!(s.field("a LONGSECRET b").as_deref(), Some("a *** b"));
        assert_eq!(s.field("a px b"), None);
        assert!(s.has_short("apxb") && !s.has_short("p x"));
        assert_eq!(s.mask_short("a px b"), "a *** b");
        assert_eq!(s.mask_long("px LONGSECRET"), "px ***");
    }

    #[test]
    fn a_marker_is_never_masked_but_a_secret_across_its_edge_is() {
        let line = format!("[{CONTAINS_SECRET}] ret");
        assert_eq!(
            mask_text(&line, &["ret"]),
            format!("[{CONTAINS_SECRET}] ***")
        );
        let edge = format!("{CONTAINS_SECRET}XY");
        assert_eq!(mask_text(&edge, &["ret)XY"]), "*** (contains a sec***");
    }

    #[test]
    fn a_secret_is_masked_as_json_writes_it_too() {
        let pem = "-----BEGIN KEY-----\nabc\\def\n-----END KEY-----";
        assert_eq!(forms(pem.as_bytes()).len(), 2);
        assert_eq!(forms(b"plain"), [b"plain".to_vec()]);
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
        assert_eq!(Captured::keep_for(10, &["a\"b"]), 14);
        // A short secret with a quote is found in a JSON line either way.
        let s = Scrub::new(["q\"t"]);
        assert!(s.has_short(r#"{"a":"q\"t"}"#) && s.has_short("q\"t"));
        assert_eq!(s.mask_short(r#"{"a":"q\"t"}"#), r#"{"a":"***"}"#);
    }

    #[test]
    fn overlapping_secrets_mask_as_one_run() {
        let out = finish(&cap(b"[abcdef]", 100), 100, &["abcd", "cdef"]);
        assert_eq!(out.text, "[***]");
    }
}
