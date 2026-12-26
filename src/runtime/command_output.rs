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
    // Per stream: bytes left, `None` once it was cut.
    let mut left: BTreeMap<&'static str, Option<usize>> = BTreeMap::new();
    let mut truncated = false;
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
            let slot = left.entry(stream).or_insert(Some(budget));
            let Some(bytes) = slot.as_mut() else {
                continue;
            };
            let line = if charge(bytes, l.line.len()) {
                mask_line(&l.line, MAX_RECEIVED_LINE_BYTES, &secrets)
            } else {
                *slot = None;
                truncated = true;
                format!("… output truncated by the server after {budget} bytes")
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
            return truncated;
        }
    }
}
