//! A process's output as the run records and returns it: bounded while it is read, then masked
//! and cut (T3). The order is what keeps a secret from leaking: a reader keeps `max + longest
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

/// Masks every secret in one piece of text (a live output line), with no cut.
pub fn mask_text(text: &str, secrets: &[impl AsRef<[u8]>]) -> String {
    let mut c = Captured::default();
    c.push(text.as_bytes(), usize::MAX);
    finish(&c, usize::MAX, secrets).text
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
    fn overlapping_secrets_mask_as_one_run() {
        let out = finish(&cap(b"[abcdef]", 100), 100, &["abcd", "cdef"]);
        assert_eq!(out.text, "[***]");
    }
}
