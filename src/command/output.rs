//! A process's output as the run records and returns it: bounded while it is read, then masked
//! and cut (R4/T3). The order is what keeps a secret from leaking: a reader keeps `max + longest
//! secret` bytes (and drains the rest, so the process never blocks on a full pipe), every
//! occurrence of a secret in what was kept is found, and the cut at `max` is made in the
//! *original* byte positions — an occurrence that starts before the cut is replaced whole, even
//! when it ends past it, so not even a prefix of a secret survives the cut.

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
        max + secrets.iter().map(|s| s.as_ref().len()).max().unwrap_or(0)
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
    let markers: Vec<usize> = (0..=data.len().saturating_sub(marker.len()))
        .filter(|&i| data[i..].starts_with(marker))
        .collect();
    let in_marker = |start: usize, len: usize| {
        markers
            .iter()
            .any(|&m| m <= start && start + len <= m + marker.len())
    };
    let mut covered = vec![false; data.len()];
    for secret in secrets.iter().map(AsRef::as_ref).filter(|s| !s.is_empty()) {
        if secret.len() > data.len() {
            continue;
        }
        for start in 0..=data.len() - secret.len() {
            if &data[start..start + secret.len()] == secret && !in_marker(start, secret.len()) {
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

/// Masks every secret in every string (keys too) of a JSON value; a number or boolean whose
/// whole text *is* a secret becomes the string `***`. One that merely contains a secret's digits
/// stays a number (`1423` with a secret `42`): it reveals nothing of a secret that is not
/// itself a number, and masking it would break every value schema with a number in it.
pub fn mask_json(value: serde_json::Value, secrets: &[impl AsRef<[u8]>]) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(mask_text(&s, secrets)),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| mask_json(v, secrets)).collect())
        }
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (mask_text(&k, secrets), mask_json(v, secrets)))
                .collect(),
        ),
        Value::Null => Value::Null,
        other => {
            let text = other.to_string();
            if secrets.iter().any(|s| s.as_ref() == text.as_bytes()) {
                Value::String(MASK.to_owned())
            } else {
                other
            }
        }
    }
}

/// A JSON result (`$SY_RESULT`) ready to record: when it was read whole and parses, masked as
/// JSON ([`mask_json`]) and written back, so a number holding a secret's digits still parses;
/// otherwise masked and cut as text ([`finish`]), for the error that quotes it.
pub fn finish_json(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    if captured.total <= max as u64
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&captured.kept)
    {
        return Output {
            text: mask_json(v, secrets).to_string(),
            bytes: captured.total,
            truncated: false,
        };
    }
    finish(captured, max, secrets)
}

/// A secret shorter than this is never masked as a substring: `***` in the middle of text whose
/// rest the reader knows (a template, a param they chose, a file the agent read back) would spell
/// it out. A free-text field holding one is replaced whole by [`CONTAINS_SECRET`] instead —
/// the run's inputs (`runtime::run_inputs`) and the agent's transcript
/// (`agent::runtime::stream_scrub::scrub_line`).
pub const SHORT_SECRET_BYTES: usize = 8;
/// A free-text field holding a short secret, in place of its text.
pub const CONTAINS_SECRET: &str = "*** (contains a secret)";

/// A run's secrets split at [`SHORT_SECRET_BYTES`]: long ones masked where they occur, short
/// ones hiding the field they are in.
pub struct Scrub {
    long: Vec<Vec<u8>>,
    short: Vec<Vec<u8>>,
}

impl Scrub {
    pub fn new<S: AsRef<[u8]>>(secrets: impl IntoIterator<Item = S>) -> Self {
        let (long, short) = secrets
            .into_iter()
            .map(|s| s.as_ref().to_vec())
            .filter(|s| !s.is_empty())
            .partition(|s| s.len() >= SHORT_SECRET_BYTES);
        Self { long, short }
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

    /// Whether `text` holds a short secret.
    pub fn has_short(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        self.short
            .iter()
            .any(|s| bytes.windows(s.len()).any(|w| w == s.as_slice()))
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
    fn a_json_result_is_masked_as_json_and_anything_else_as_text() {
        let out = finish_json(
            &cap(br#" {"count": 1423, "id": 42, "s": "x42"} "#, 100),
            100,
            &["42"],
        );
        assert_eq!(out.text, r#"{"count":1423,"id":"***","s":"x***"}"#);
        assert!(!out.truncated);
        let out = finish_json(&cap(b"not json 42", 100), 100, &["42"]);
        assert_eq!(out.text, "not json ***");
        let big = format!(r#"{{"a":"{}"}}"#, "x".repeat(50));
        let out = finish_json(&cap(big.as_bytes(), 100), 10, &["42"]);
        assert!(out.truncated);
        assert_eq!(out.text.len(), 10);
    }

    #[test]
    fn overlapping_secrets_mask_as_one_run() {
        let out = finish(&cap(b"[abcdef]", 100), 100, &["abcd", "cdef"]);
        assert_eq!(out.text, "[***]");
    }

    #[test]
    fn json_masks_strings_keys_and_a_number_that_is_a_secret() {
        let v = serde_json::json!({"k1234": "a1234b", "n": 1234, "c": 12345, "m": 7, "z": null});
        assert_eq!(
            mask_json(v, &["1234"]),
            serde_json::json!({"k***": "a***b", "n": MASK, "c": 12345, "m": 7, "z": null})
        );
        let v = serde_json::json!({"b": true, "f": false, "x": 1.5, "y": 21.53});
        assert_eq!(
            mask_json(v, &["true", "1.5"]),
            serde_json::json!({"b": MASK, "f": false, "x": MASK, "y": 21.53})
        );
    }
}
