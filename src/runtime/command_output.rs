//! A command's live output on the server (roadmap Fáze 6, T7): every line a backend hands on is
//! masked once more against the run's credentials (a runner masked it already — defence in
//! depth) and only then cut (`mask_line`; a runner already cut it at `MAX_LINE_BYTES`), stored in `run_events` in batches (100 lines or 200 ms) and published as an `output`
//! event. Ends when the job's line channel closes.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use uuid::Uuid;

use crate::command::output::mask_line;
use crate::exec::{MAX_RECEIVED_LINE_BYTES, OutputLine, Stream};
use crate::store::RunStore;

use super::registry::{RunEvent, RunEvents};

const BATCH: usize = 100;
const FLUSH: Duration = Duration::from_millis(200);

fn stream_name(s: Stream) -> &'static str {
    match s {
        Stream::Stdout => "stdout",
        Stream::Stderr => "stderr",
    }
}

pub(crate) async fn consume(
    mut rx: mpsc::Receiver<OutputLine>,
    run_id: Uuid,
    runs: RunStore,
    events: Option<Arc<RunEvents>>,
    secrets: Vec<Vec<u8>>,
) {
    let mut seq: u32 = 0;
    let mut batch: Vec<(u32, &'static str, String)> = Vec::new();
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
            seq += 1;
            let line = mask_line(&l.line, MAX_RECEIVED_LINE_BYTES, &secrets);
            if let Some(ev) = &events {
                ev.publish(RunEvent::Output {
                    run_id,
                    seq,
                    stream: l.stream,
                    line: line.clone(),
                });
            }
            batch.push((seq, stream_name(l.stream), line));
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
            return;
        }
    }
}
