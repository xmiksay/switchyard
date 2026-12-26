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
pub fn finish(captured: &Captured, max: usize, secrets: &[impl AsRef<[u8]>]) -> Output {
    let data = &captured.kept;
    let mut covered = vec![false; data.len()];
    for secret in secrets.iter().map(AsRef::as_ref).filter(|s| !s.is_empty()) {
        if secret.len() > data.len() {
            continue;
        }
        for start in 0..=data.len() - secret.len() {
            if &data[start..start + secret.len()] == secret {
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

/// Masks every secret in every string (keys too) of a JSON value.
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
        other => other,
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
    fn overlapping_secrets_mask_as_one_run() {
        let out = finish(&cap(b"[abcdef]", 100), 100, &["abcd", "cdef"]);
        assert_eq!(out.text, "[***]");
    }
}
