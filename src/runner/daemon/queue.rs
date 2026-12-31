//! The daemon's frame queue: one ordered queue that outlives a connection. Live `event` frames
//! are capped ([`EVENT_CAP`]): past it a new one is dropped (and counted), so a chatty command
//! during a long outage cannot grow the daemon's memory without limit — the lines are best
//! effort anyway (a lease past its TTL is gone on the server, and `finish` carries the output).
//! `started`, `finish` and the `chat` stream are never dropped: the chat is the session's
//! transcript, which no `finish` carries, and its own budget (`max_output_bytes`) bounds it.
//! Neither is a `memory` frame (issue #65): an agent's memory is stored only through them, and
//! the agent's limits (files, bytes) bound what one run can have in flight.

use std::collections::VecDeque;
use std::sync::Mutex;

use tokio::sync::Notify;

use crate::exec::Stream;
use crate::runner::protocol::RunnerFrame;

/// A live line that may be dropped under backpressure (everything but the chat).
fn droppable(frame: &RunnerFrame) -> bool {
    matches!(frame, RunnerFrame::Event { stream, .. } if *stream != Stream::Chat)
}

/// At most this many `event` frames wait (each up to 4 KiB: a few MiB at most).
pub const EVENT_CAP: usize = 1024;

#[derive(Default)]
struct State {
    frames: VecDeque<RunnerFrame>,
    events: usize,
    dropped: u64,
}

pub struct Queue {
    state: Mutex<State>,
    notify: Notify,
    cap: usize,
}

impl Default for Queue {
    fn default() -> Self {
        Self::with_cap(EVENT_CAP)
    }
}

impl Queue {
    pub fn with_cap(cap: usize) -> Self {
        Self {
            state: Mutex::default(),
            notify: Notify::new(),
            cap,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A poisoned lock only means a panic elsewhere; the queue is still consistent.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn push(&self, frame: RunnerFrame) {
        let event = droppable(&frame);
        {
            let mut s = self.lock();
            if event && s.events >= self.cap {
                s.dropped += 1;
                if s.dropped.is_power_of_two() {
                    tracing::warn!(
                        dropped = s.dropped,
                        "runner: output lines dropped, the server is not taking them"
                    );
                }
                return;
            }
            if event {
                s.events += 1;
            }
            s.frames.push_back(frame);
        }
        self.notify.notify_one();
    }

    fn try_pop(&self) -> Option<RunnerFrame> {
        let mut s = self.lock();
        let frame = s.frames.pop_front()?;
        if droppable(&frame) {
            s.events -= 1;
        }
        Some(frame)
    }

    /// The oldest frame, waiting for one. Cancel-safe: a frame is taken only when it is returned.
    pub async fn pop(&self) -> RunnerFrame {
        loop {
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            // `notify_one` keeps a permit when nobody waits: a push in between is not missed.
            self.notify.notified().await;
        }
    }

    /// Events dropped so far.
    pub fn dropped(&self) -> u64 {
        self.lock().dropped
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::runner::protocol::JobResult;

    #[tokio::test]
    async fn events_past_the_cap_are_dropped_but_finish_is_kept() {
        let q = Queue::with_cap(2);
        let lease = Uuid::new_v4();
        q.push(RunnerFrame::Started { lease });
        for seq in 1..=5 {
            q.push(RunnerFrame::Event {
                lease,
                seq,
                stream: Stream::Stdout,
                line: format!("line {seq}"),
            });
        }
        q.push(RunnerFrame::Finish {
            lease,
            result: JobResult::SpawnFailed {
                message: "x".into(),
            },
        });
        assert_eq!(q.dropped(), 3);
        assert!(matches!(q.pop().await, RunnerFrame::Started { .. }));
        assert!(matches!(q.pop().await, RunnerFrame::Event { seq: 1, .. }));
        assert!(matches!(q.pop().await, RunnerFrame::Event { seq: 2, .. }));
        assert!(matches!(q.pop().await, RunnerFrame::Finish { .. }));
        // Room again once taken.
        q.push(RunnerFrame::Event {
            lease,
            seq: 6,
            stream: Stream::Stdout,
            line: "again".into(),
        });
        assert!(matches!(q.pop().await, RunnerFrame::Event { seq: 6, .. }));
    }

    #[test]
    fn memory_frames_are_never_dropped() {
        let q = Queue::with_cap(0);
        let lease = Uuid::new_v4();
        q.push(RunnerFrame::Memory {
            lease,
            sync: crate::runner::protocol::MemorySync {
                seq: 1,
                file: "notes".into(),
                base: None,
                change: crate::runner::protocol::MemoryChange::Delete,
            },
        });
        assert_eq!(q.dropped(), 0);
        assert!(q.try_pop().is_some());
    }

    #[test]
    fn chat_lines_are_never_dropped() {
        let q = Queue::with_cap(1);
        let lease = Uuid::new_v4();
        for (seq, stream) in [(1, Stream::Stdout), (2, Stream::Chat), (3, Stream::Chat)] {
            q.push(RunnerFrame::Event {
                lease,
                seq,
                stream,
                line: "x".into(),
            });
        }
        assert_eq!(
            q.dropped(),
            0,
            "the chat does not take the live lines' room"
        );
    }
}
