//! A command's live output on the server (roadmap Fáze 6, R6/T7): every line a backend hands on is
//! masked once more against the run's credentials (a runner masked it already — defence in
//! depth) and only then cut (`mask_line`; a runner already cut it at `MAX_LINE_BYTES`), stored in
//! `run_events` in batches (100 lines or 200 ms) and published as an `output` event. Each stream
//! stores at most `budget` bytes (`exec::charge`, the runner's own count): a runner that ignores
//! its limit cannot fill the database. Past it one marker line is stored and the rest of that
//! stream is read and dropped, so the runner never blocks. Ends when the job's line channel
//! closes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::command::output::mask_line;
use crate::exec::{MAX_RECEIVED_LINE_BYTES, OutputLine, charge};
use crate::store::RunStore;

use super::registry::{RunEvent, RunEvents};

const BATCH: usize = 100;
const FLUSH: Duration = Duration::from_millis(200);

/// Asks [`consume`] to store every line already handed to it, answering once they are stored.
pub(crate) type FlushRequest = oneshot::Sender<()>;

/// What woke the consumer.
enum Step {
    /// A line, or `None`: the job's line channel closed.
    Line(Option<OutputLine>),
    /// The batch waited [`FLUSH`] for another line.
    Quiet,
    /// A flush was asked for (`None`: nobody will ask again).
    Flush(Option<FlushRequest>),
}

/// Stores and publishes the job's lines; `true` when a stream hit `budget` and was cut. A
/// `flush` request stores everything received so far at once — a session's turn, so a Stop
/// right after it (which drops the run's body, and this batch with it) cannot lose its chat.
pub(crate) async fn consume(
    mut rx: mpsc::Receiver<OutputLine>,
    run_id: Uuid,
    runs: RunStore,
    events: Option<Arc<RunEvents>>,
    secrets: Vec<Vec<u8>>,
    budget: usize,
    mut flush: Option<mpsc::Receiver<FlushRequest>>,
) -> bool {
    let mut out = Batch {
        run_id,
        events,
        secrets,
        received: Received::new(budget),
        seq: 0,
        lines: Vec::new(),
    };
    loop {
        let pending = !out.lines.is_empty();
        let line = async {
            if !pending {
                return Step::Line(rx.recv().await);
            }
            match tokio::time::timeout(FLUSH, rx.recv()).await {
                Ok(line) => Step::Line(line),
                Err(_) => Step::Quiet,
            }
        };
        let asked = async {
            match flush.as_mut() {
                Some(f) => Step::Flush(f.recv().await),
                None => std::future::pending().await,
            }
        };
        let step = tokio::select! {
            step = line => step,
            step = asked => step,
        };
        match step {
            Step::Line(Some(l)) => {
                if out.push(l) < BATCH {
                    continue;
                }
                out.store(&runs).await;
            }
            Step::Line(None) => {
                out.store(&runs).await;
                return out.received.truncated;
            }
            Step::Quiet => out.store(&runs).await,
            Step::Flush(None) => flush = None,
            Step::Flush(Some(ack)) => {
                while let Ok(l) = rx.try_recv() {
                    out.push(l);
                }
                out.store(&runs).await;
                let _ = ack.send(());
            }
        }
    }
}

/// The lines received and not stored yet.
struct Batch {
    run_id: Uuid,
    events: Option<Arc<RunEvents>>,
    secrets: Vec<Vec<u8>>,
    received: Received,
    seq: u32,
    lines: Vec<(u32, &'static str, String)>,
}

impl Batch {
    /// Masks, cuts, publishes and keeps `l`; the batch's size.
    fn push(&mut self, l: OutputLine) -> usize {
        let stream = l.stream.as_str();
        let Some(line) = self.received.take(stream, &l.line, &self.secrets) else {
            return self.lines.len();
        };
        self.seq += 1;
        if let Some(ev) = &self.events {
            ev.publish(RunEvent::Output {
                run_id: self.run_id,
                seq: self.seq,
                stream: l.stream,
                line: line.clone(),
            });
        }
        self.lines.push((self.seq, stream, line));
        self.lines.len()
    }

    async fn store(&mut self, runs: &RunStore) {
        if self.lines.is_empty() {
            return;
        }
        let rows: Vec<(u32, &str, &str)> = self
            .lines
            .iter()
            .map(|(s, st, l)| (*s, *st, l.as_str()))
            .collect();
        if let Err(e) = runs.append_events(self.run_id, &rows).await {
            tracing::warn!(error = %e, run_id = %self.run_id, "storing live output failed");
        }
        self.lines.clear();
    }
}

/// The server's per-stream budget over the lines a backend hands on.
pub(crate) struct Received {
    budget: usize,
    /// Per stream: bytes left, `None` once it was cut.
    left: BTreeMap<&'static str, Option<usize>>,
    /// A stream hit `budget` and was cut.
    pub(crate) truncated: bool,
}

impl Received {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            budget,
            left: BTreeMap::new(),
            truncated: false,
        }
    }

    /// The line to store for `line` on `stream`: masked and cut, the truncation marker when it
    /// does not fit, `None` once the stream was cut.
    pub(crate) fn take(
        &mut self,
        stream: &'static str,
        line: &str,
        secrets: &[Vec<u8>],
    ) -> Option<String> {
        let slot = self.left.entry(stream).or_insert(Some(self.budget));
        let bytes = slot.as_mut()?;
        if charge(bytes, line.len()) {
            return Some(mask_line(line, MAX_RECEIVED_LINE_BYTES, secrets));
        }
        *slot = None;
        self.truncated = true;
        Some(format!(
            "… output truncated by the server after {} bytes",
            self.budget
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Stream;
    use crate::model::Scope;
    use crate::store::NewRun;

    #[tokio::test]
    async fn a_flush_stores_every_line_received_before_it() -> anyhow::Result<()> {
        let Some(db) = crate::store::test_support::ScratchDb::create().await? else {
            return Ok(());
        };
        let runs = RunStore::new(db.db.clone());
        let user = db.create_user().await?;
        let run_id = runs
            .start(&NewRun::for_tests(Scope::User(user), Some(user), "ep"))
            .await?;
        let (lines, rx) = mpsc::channel(16);
        let (ask, asked) = mpsc::channel(1);
        let consumer = tokio::spawn(consume(
            rx,
            run_id,
            runs.clone(),
            None,
            Vec::new(),
            1 << 20,
            Some(asked),
        ));
        for (stream, line) in [(Stream::Input, "hi"), (Stream::Chat, "answer")] {
            lines
                .send(OutputLine {
                    stream,
                    line: line.into(),
                })
                .await?;
        }
        let (ack, stored) = oneshot::channel();
        ask.send(ack).await?;
        stored.await?;
        // Stored at once, not after the quiet period, and still taking lines.
        let got = runs.events(run_id, 0, 10).await?;
        assert_eq!(
            got,
            [
                (1, "input".to_owned(), "hi".to_owned()),
                (2, "chat".to_owned(), "answer".to_owned()),
            ]
        );
        drop((lines, ask));
        assert!(!consumer.await?, "nothing was cut");
        db.teardown().await
    }
}
