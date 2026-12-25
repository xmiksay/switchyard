//! One stream of a process being read (split from `local.rs`): into a bounded buffer — the
//! first `keep` bytes, the rest drained so the process never blocks on a full pipe — and, with a
//! [`Tap`], line by line to whoever shows live output (Fáze 6). A line is cut at
//! [`MAX_LINE_BYTES`] with `…`; once the stream has sent `budget` bytes of lines no more are sent;
//! a full channel drops the line rather than slow the process down.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use crate::command::Captured;

use super::{OutputLine, Stream};

/// The longest line sent live; longer ones are cut.
pub const MAX_LINE_BYTES: usize = 4096;

pub(super) struct Tap {
    pub tx: mpsc::Sender<OutputLine>,
    pub stream: Stream,
    /// Bytes of lines this stream may still send.
    pub budget: usize,
}

impl Tap {
    fn send(&mut self, raw: &[u8]) {
        if self.budget == 0 {
            return;
        }
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let mut line = String::from_utf8_lossy(&raw[..raw.len().min(MAX_LINE_BYTES)]).into_owned();
        if raw.len() > MAX_LINE_BYTES {
            line.push('…');
        }
        self.budget = self.budget.saturating_sub(raw.len() + 1);
        let _ = self.tx.try_send(OutputLine {
            stream: self.stream,
            line,
        });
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
                                tap.send(&pending);
                                pending.clear();
                            } else if pending.len() <= MAX_LINE_BYTES {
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
            tap.send(&pending);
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
        assert!(lines[2].ends_with('…'));
        assert_eq!(lines[3], "last");

        let (tx, mut rx) = mpsc::channel(16);
        let tap = Tap {
            tx,
            stream: Stream::Stderr,
            budget: 5,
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
}
