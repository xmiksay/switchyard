//! One stream of a process being read (split from `local.rs`): into a bounded buffer — the
//! first `keep` bytes, the rest drained so the process never blocks on a full pipe — and, with a
//! [`Tap`], line by line to whoever shows live output (Fáze 6). A line is handed on uncut, up to
//! `keep + 1` bytes: whoever receives it masks first and only then cuts it at [`MAX_LINE_BYTES`]
//! (`command::output::mask_line`), so a secret straddling the cut is still masked (I4). A stream
//! sends at most `budget` bytes of lines ([`charge`]); a full channel drops the line rather than
//! slow the process down.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use crate::command::Captured;
use crate::command::output::MASK;

use super::{OutputLine, Stream};

/// The longest line shown live; longer ones are cut (after masking).
pub const MAX_LINE_BYTES: usize = 4096;

/// The longest line the server takes from a runner: a runner's cut line plus its `…`. Masking
/// never grows a line — a mask replaces at least
/// [`MIN_MASKED_BYTES`](crate::command::output::MIN_MASKED_BYTES) bytes with `***` (#72) — but for
/// a secret the cut runs through: one starting at the last byte kept becomes a whole `***`, two
/// bytes past the cut. Only a misbehaving runner hits it.
pub const MAX_RECEIVED_LINE_BYTES: usize = MAX_LINE_BYTES + MASK.len() - 1 + '…'.len_utf8();

pub(super) struct Tap {
    pub tx: mpsc::Sender<OutputLine>,
    pub stream: Stream,
    /// Bytes of lines this stream may still send.
    pub budget: usize,
    /// Bytes of one line kept: [`MAX_LINE_BYTES`] plus the longest secret
    /// (`exec::keep_for`). One more marks the line as longer.
    pub keep: usize,
    /// Wait for room instead of dropping a line (an agent's stream-json: its last line is the
    /// result the runtime must see).
    pub lossless: bool,
    /// Masked out of every line before it leaves: what the executor itself added (a checkout's
    /// git header, the operator's Claude credential), which the lease's own mask cannot know.
    pub mask: Vec<String>,
}

/// Charges a line of `len` bytes and its newline to a stream's `budget`: `true` when it fits.
/// The first line that does not fit ends the stream, so no later, shorter one slips through. The
/// runner's tap and the server's store (`runtime::command_output`) count the same way.
pub(crate) fn charge(budget: &mut usize, len: usize) -> bool {
    match budget.checked_sub(len + 1) {
        Some(left) => {
            *budget = left;
            true
        }
        None => {
            *budget = 0;
            false
        }
    }
}

/// What a line costs the stream's budget: the bytes of the text handed on (invalid UTF-8 already
/// replaced, as the server receives it), plus the `…` a line past [`MAX_LINE_BYTES`] gains when it
/// is cut. Never less than what the server charges for the same line, so a runner within its
/// limit is never cut by the server.
fn charged_len(line: &str) -> usize {
    if line.len() > MAX_LINE_BYTES {
        line.len() + '…'.len_utf8()
    } else {
        line.len()
    }
}

impl Tap {
    async fn send(&mut self, raw: &[u8]) {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let line = String::from_utf8_lossy(&raw[..raw.len().min(self.keep + 1)]);
        let line = crate::command::output::mask_text(&line, &self.mask);
        if !charge(&mut self.budget, charged_len(&line)) {
            return;
        }
        let line = OutputLine {
            stream: self.stream,
            line,
        };
        if self.lossless {
            let _ = self.tx.send(line).await;
        } else {
            let _ = self.tx.try_send(line);
        }
    }
}

/// One stream being read into a bounded buffer.
pub(super) struct Reader {
    buf: Arc<Mutex<Captured>>,
    task: tokio::task::JoinHandle<()>,
}

pub(super) fn reader<R>(stream: Option<R>, keep: usize, mut tap: Option<Tap>) -> Reader
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let buf = Arc::new(Mutex::new(Captured::default()));
    let sink = Arc::clone(&buf);
    let task = tokio::spawn(async move {
        let Some(mut stream) = stream else { return };
        let mut chunk = vec![0u8; 16 * 1024];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut b) = sink.lock() {
                        b.push(&chunk[..n], keep);
                    }
                    if let Some(tap) = tap.as_mut() {
                        for &byte in &chunk[..n] {
                            if byte == b'\n' {
                                tap.send(&pending).await;
                                pending.clear();
                            } else if pending.len() <= tap.keep {
                                pending.push(byte);
                            }
                        }
                    }
                }
            }
        }
        if let Some(tap) = tap.as_mut()
            && !pending.is_empty()
        {
            tap.send(&pending).await;
        }
    });
    Reader { buf, task }
}

impl Reader {
    /// What was read by EOF, or by `wait` if the stream stays open.
    pub(super) async fn collect(self, wait: Duration) -> Captured {
        let Reader { buf, mut task } = self;
        if tokio::time::timeout(wait, &mut task).await.is_err() {
            task.abort();
        }
        buf.lock().map(|b| b.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lines_are_tapped_cut_and_budgeted() {
        let (tx, mut rx) = mpsc::channel(16);
        let long = "x".repeat(MAX_LINE_BYTES + 10);
        let data = format!("one\r\ntwo\n{long}\nlast");
        let tap = Tap {
            tx,
            stream: Stream::Stdout,
            budget: 10_000,
            keep: MAX_LINE_BYTES + 5,
            lossless: false,
            mask: Vec::new(),
        };
        let r = reader(
            Some(std::io::Cursor::new(data.into_bytes())),
            100,
            Some(tap),
        );
        let captured = r.collect(Duration::from_secs(5)).await;
        assert_eq!(captured.kept.len(), 100);
        let mut lines = Vec::new();
        while let Ok(l) = rx.try_recv() {
            lines.push(l.line);
        }
        assert_eq!(lines[0], "one");
        assert_eq!(lines[1], "two");
        assert_eq!(lines[2].len(), MAX_LINE_BYTES + 6, "uncut, up to keep + 1");
        assert_eq!(lines[3], "last");

        let (tx, mut rx) = mpsc::channel(16);
        let tap = Tap {
            tx,
            stream: Stream::Stderr,
            budget: 7,
            keep: MAX_LINE_BYTES,
            lossless: false,
            mask: Vec::new(),
        };
        let r = reader(
            Some(std::io::Cursor::new(b"abcdef\nnext\n".to_vec())),
            100,
            Some(tap),
        );
        r.collect(Duration::from_secs(5)).await;
        assert_eq!(
            rx.try_recv().map(|l| l.line).ok(),
            Some("abcdef".to_owned())
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_line_that_does_not_fit_ends_the_stream() {
        let mut budget = 10;
        assert!(charge(&mut budget, 4));
        assert_eq!(budget, 5);
        assert!(!charge(&mut budget, 5));
        assert_eq!(budget, 0);
        assert!(!charge(&mut budget, 0));
    }

    #[tokio::test]
    async fn a_secret_straddling_the_cut_is_masked_whole() {
        let secret = "SECRET-TOKEN-VALUE";
        let line = format!("{}{secret}{}\n", "x".repeat(4090), "y".repeat(100));
        let (tx, mut rx) = mpsc::channel(4);
        let tap = Tap {
            tx,
            stream: Stream::Stdout,
            budget: 1 << 20,
            keep: crate::command::Captured::keep_for(MAX_LINE_BYTES, &[secret]),
            lossless: false,
            mask: Vec::new(),
        };
        let r = reader(Some(std::io::Cursor::new(line.into_bytes())), 10, Some(tap));
        r.collect(Duration::from_secs(5)).await;
        let sent = rx.try_recv().map(|l| l.line).unwrap_or_default();
        let shown = crate::command::output::mask_line(&sent, MAX_LINE_BYTES, &[secret]);
        assert!(!shown.contains("SECRE"), "a prefix of the secret leaked");
        assert!(shown.starts_with(&"x".repeat(4090)));
        assert!(shown.ends_with("***…"), "{}", &shown[4080..]);
    }

    #[tokio::test]
    async fn the_server_counts_what_the_runner_counted() {
        // Invalid UTF-8 grows threefold as U+FFFD; a long line gains its `…` when cut.
        let mut data = Vec::new();
        for i in 0..40 {
            let len = if i % 4 == 0 { MAX_LINE_BYTES + 50 } else { 700 };
            data.extend(std::iter::repeat_n(0xFFu8, len));
            data.push(b'\n');
        }
        let budget = 30_000;
        let (tx, mut rx) = mpsc::channel(64);
        let tap = Tap {
            tx,
            stream: Stream::Stdout,
            budget,
            keep: MAX_LINE_BYTES,
            lossless: false,
            mask: Vec::new(),
        };
        reader(Some(std::io::Cursor::new(data)), 10, Some(tap))
            .collect(Duration::from_secs(5))
            .await;
        let mut server = crate::runtime::Received::new(budget);
        let mut sent = 0;
        while let Ok(l) = rx.try_recv() {
            // What the daemon puts on the wire (`runner::daemon::jobs`).
            let wire = crate::command::output::mask_line(&l.line, MAX_LINE_BYTES, &[] as &[&str]);
            let stored = server.take("stdout", &wire, &[]);
            assert_eq!(stored.as_deref(), Some(wire.as_str()));
            sent += 1;
        }
        assert!(sent > 3, "the runner sent only {sent} lines");
        assert!(sent < 40, "the runner never reached its budget");
        assert!(!server.truncated);
    }

    #[tokio::test]
    async fn a_tap_masks_what_the_executor_added() {
        let (tx, mut rx) = mpsc::channel(16);
        let tap = Tap {
            tx,
            stream: Stream::Stderr,
            budget: 10_000,
            keep: MAX_LINE_BYTES,
            lossless: false,
            mask: vec!["sk-operator".to_owned()],
        };
        let r = reader(
            Some(std::io::Cursor::new(b"key=sk-operator\n".to_vec())),
            100,
            Some(tap),
        );
        r.collect(Duration::from_secs(5)).await;
        assert_eq!(
            rx.try_recv().map(|l| l.line).ok().as_deref(),
            Some("key=***")
        );
    }
}
