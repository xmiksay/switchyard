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

use tokio::sync::mpsc;
use uuid::Uuid;

use crate::command::output::mask_line;
use crate::exec::{MAX_RECEIVED_LINE_BYTES, OutputLine, charge};
use crate::store::RunStore;

use super::registry::{RunEvent, RunEvents};

const BATCH: usize = 100;
const FLUSH: Duration = Duration::from_millis(200);

/// Stores and publishes the job's lines; `true` when a stream hit `budget` and was cut.
pub(crate) async fn consume(
    mut rx: mpsc::Receiver<OutputLine>,
    run_id: Uuid,
    runs: RunStore,
    events: Option<Arc<RunEvents>>,
    secrets: Vec<Vec<u8>>,
    budget: usize,
) -> bool {
    let mut seq: u32 = 0;
    let mut batch: Vec<(u32, &'static str, String)> = Vec::new();
    let mut received = Received::new(budget);
    loop {
        let next = if batch.is_empty() {
            rx.recv().await.map(Some)
        } else {
            match tokio::time::timeout(FLUSH, rx.recv()).await {
                Ok(line) => line.map(Some),
                Err(_) => Some(None),
            }
        };
        let closed = next.is_none();
        if let Some(Some(l)) = next {
            let stream = l.stream.as_str();
            let Some(line) = received.take(stream, &l.line, &secrets) else {
                continue;
            };
            seq += 1;
            if let Some(ev) = &events {
                ev.publish(RunEvent::Output {
                    run_id,
                    seq,
                    stream: l.stream,
                    line: line.clone(),
                });
            }
            batch.push((seq, stream, line));
            if batch.len() < BATCH {
                continue;
            }
        }
        if !batch.is_empty() {
            let rows: Vec<(u32, &str, &str)> = batch
                .iter()
                .map(|(s, st, l)| (*s, *st, l.as_str()))
                .collect();
            if let Err(e) = runs.append_events(run_id, &rows).await {
                tracing::warn!(error = %e, %run_id, "storing live output failed");
            }
            batch.clear();
        }
        if closed {
            return received.truncated;
        }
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
