//! The memory watcher of an agent's run (issue #65): while the CLI runs, the memory directory the
//! runtime wrote (`Prepared::memory_dir`) is synced up to the server, change by change, so a run
//! that crashes or times out still leaves what it remembered (Rozhodnutí #65/6).
//!
//! - **Wake-up:** inotify on the directory (nix's `inotify`, an fd under tokio's `AsyncFd`),
//!   debounced [`DEBOUNCE`]; it only says "look again". The core is a scan of the directory
//!   ([`Workspace::scan_dir`]: `O_NOFOLLOW`, regular files only) diffed by the pure
//!   [`Tracker`]. No inotify (its limits, `fs.inotify.max_user_instances`; an exotic fs) or a lost
//!   watch (the directory removed): a scan every [`POLL`]; with one, a safety rescan every
//!   [`RESCAN`] anyway.
//! - **Acks:** each one moves the tracker on and is followed by a rescan (a file changed while its
//!   sync was in flight goes next, from the new base). Stored text that differs from the local
//!   file (a merge, masking) is written back — the one write down, only to the run's own file and
//!   only while it still holds what was sent.
//! - **Refusals:** appended to `<dir>/.refused` and told on the run's stderr as one masked line
//!   `memory: refused <file>.md: <reason>`.
//! - **Lost acks:** a sync unanswered for [`ACK_TIMEOUT`] (its ack was lost while the runner
//!   reconnected) is sent again as it was; the server replays the ack of a `seq` it answered.
//! - **Final sweep:** once the process ended, scans and waits for the acks — a file changed while
//!   its sync was in flight goes up after the ack — up to [`FINAL_WAIT`], never past the lease's
//!   deadline. Only then does the job end, so every `memory` frame precedes its `finish`.
//!
//! Nothing here logs memory text, only names and counts.

use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::path::Path;
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use tokio::io::unix::AsyncFd;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior};

use super::{MemoryIo, OutputLine, Stream, Workspace};
use crate::agent::memory::REFUSED_FILE;
use crate::agent::memory::sync::{Effect, Seen, Tracker};
use crate::command::output::mask_text;
use crate::runner::protocol::MemoryJob;

const DEBOUNCE: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_secs(1);
const RESCAN: Duration = Duration::from_secs(5);
const FINAL_WAIT: Duration = Duration::from_secs(15);
const ACK_TIMEOUT: Duration = Duration::from_secs(10);

/// One run's memory sync: the directory (relative to `ws/`), its tracker and channels.
pub(super) struct MemoryWatch {
    dir: String,
    tracker: Tracker,
    io: MemoryIo,
    lines: Option<mpsc::Sender<OutputLine>>,
    secrets: Vec<String>,
    /// The last scan failed (logged once until one succeeds).
    failing: bool,
    /// [`ACK_TIMEOUT`]; shorter in tests.
    ack_timeout: Duration,
}

impl MemoryWatch {
    /// Seeded with what `prepare` wrote, so nothing of it is sent back.
    pub(super) fn new(
        dir: String,
        job: &MemoryJob,
        io: MemoryIo,
        lines: Option<mpsc::Sender<OutputLine>>,
        secrets: Vec<String>,
    ) -> Self {
        Self {
            dir,
            tracker: Tracker::new(job, secrets.clone()),
            io,
            lines,
            secrets,
            failing: false,
            ack_timeout: ACK_TIMEOUT,
        }
    }

    async fn sync(&mut self, ws: &Workspace) {
        let listing = match ws.scan_dir(&self.dir, self.tracker.read_limit()) {
            Ok(l) => l.unwrap_or_default(),
            Err(e) => {
                if !self.failing {
                    tracing::warn!(error = %e, "runner: listing an agent's memory failed");
                }
                self.failing = true;
                return;
            }
        };
        self.failing = false;
        let mut effects = self.tracker.scan(listing);
        effects.extend(
            self.tracker
                .resend_overdue(std::time::Instant::now(), self.ack_timeout),
        );
        self.apply(ws, effects).await;
    }

    async fn apply(&mut self, ws: &Workspace, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Send(sync) => {
                    let _ = self.io.syncs.send(sync);
                }
                Effect::WriteBack {
                    file,
                    content,
                    expect,
                    version,
                } => {
                    let path = format!("{}/{file}.md", self.dir);
                    // Fingerprinted as a listing would (`Seen::sig`); anything but a regular file
                    // (or an error reading it) is `Seen::Other` / `Seen::Unreadable`, which never
                    // matches `expect`.
                    let now = match ws.read_file(&path, self.tracker.read_limit()) {
                        Ok(None) => None,
                        Ok(Some((data, size))) => Some(Seen::File { data, size }.sig()),
                        Err(_) => Some(Seen::Unreadable.sig()),
                    };
                    if now != expect {
                        // Written again since: that write goes up next instead.
                        continue;
                    }
                    // A known race: an agent write landing between this check and the write
                    // below is overwritten (never sent). The window is two syscalls, and nothing
                    // short of locking the agent out of its own file closes it.
                    match ws.write_file(&path, &content) {
                        Ok(()) => self.tracker.wrote_back(&file, version),
                        Err(e) => {
                            tracing::warn!(error = %e, file = %file, "runner: writing a memory back failed");
                        }
                    }
                }
                Effect::Refused { event, .. } => {
                    let path = format!("{}/{REFUSED_FILE}", self.dir);
                    if let Err(e) = ws.write_file(&path, &self.tracker.refused_text()) {
                        tracing::warn!(error = %e, "runner: writing the memory refusals failed");
                    }
                    if let Some(tx) = &self.lines {
                        let line = mask_text(&event, &self.secrets);
                        let _ = tx
                            .send(OutputLine {
                                stream: Stream::Stderr,
                                line,
                            })
                            .await;
                    }
                }
            }
        }
    }

    async fn on_ack(&mut self, ws: &Workspace, ack: crate::runner::protocol::MemoryAck) {
        let effects = self.tracker.on_ack(ack);
        self.apply(ws, effects).await;
    }
}

/// An inotify descriptor tokio can poll (nix's type gives `AsFd` only).
struct Notify(Inotify);

impl AsRawFd for Notify {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_fd().as_raw_fd()
    }
}

fn watcher(path: &Path) -> Option<AsyncFd<Notify>> {
    let flags = AddWatchFlags::IN_CLOSE_WRITE
        | AddWatchFlags::IN_MOVED_TO
        | AddWatchFlags::IN_MOVED_FROM
        | AddWatchFlags::IN_DELETE
        | AddWatchFlags::IN_CREATE
        | AddWatchFlags::IN_DELETE_SELF
        | AddWatchFlags::IN_MOVE_SELF;
    let made = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
        .and_then(|i| i.add_watch(path, flags).map(|_| i));
    match made {
        Ok(i) => AsyncFd::new(Notify(i)).ok(),
        Err(e) => {
            tracing::warn!(error = %e, "runner: no inotify for an agent's memory, polling it");
            None
        }
    }
}

/// Waits for the next events; `false` once the watch is gone (the directory removed or moved).
async fn woken(fd: &Option<AsyncFd<Notify>>) -> bool {
    let Some(fd) = fd else {
        return std::future::pending().await;
    };
    loop {
        let Ok(mut guard) = fd.readable().await else {
            return false;
        };
        match guard.get_inner().0.read_events() {
            Ok(events) => {
                let gone = AddWatchFlags::IN_IGNORED
                    | AddWatchFlags::IN_DELETE_SELF
                    | AddWatchFlags::IN_MOVE_SELF;
                return !events.iter().any(|e| e.mask.intersects(gone));
            }
            Err(Errno::EAGAIN) => guard.clear_ready(),
            Err(_) => return false,
        }
    }
}

/// Reads what the debounce let pile up.
fn drain(fd: &Option<AsyncFd<Notify>>) {
    if let Some(fd) = fd {
        while fd.get_ref().0.read_events().is_ok() {}
    }
}

fn ticker(every: Duration) -> tokio::time::Interval {
    let mut t = tokio::time::interval_at(Instant::now() + every, every);
    t.set_missed_tick_behavior(MissedTickBehavior::Delay);
    t
}

/// Syncs `w`'s directory until `done` (the process ended), then the final sweep, which ends by
/// `deadline` (the lease's) at the latest.
pub(super) async fn run(
    ws: &Workspace,
    w: MemoryWatch,
    done: oneshot::Receiver<()>,
    deadline: std::time::Instant,
) {
    watch(ws, w, done, true, deadline).await
}

async fn watch(
    ws: &Workspace,
    mut w: MemoryWatch,
    done: oneshot::Receiver<()>,
    inotify: bool,
    deadline: std::time::Instant,
) {
    let mut notify = match ws.dir(&w.dir) {
        Ok(path) if inotify => watcher(&path),
        _ => None,
    };
    let mut tick = ticker(if notify.is_some() { RESCAN } else { POLL });
    let mut acks_open = true;
    tokio::pin!(done);
    loop {
        tokio::select! {
            _ = &mut done => break,
            ack = w.io.acks.recv(), if acks_open => match ack {
                Some(ack) => w.on_ack(ws, ack).await,
                None => acks_open = false,
            },
            alive = woken(&notify) => {
                if !alive {
                    notify = None;
                    tick = ticker(POLL);
                }
                tokio::time::sleep(DEBOUNCE).await;
                drain(&notify);
            }
            _ = tick.tick() => {}
        }
        w.sync(ws).await;
    }
    let until = (Instant::now() + FINAL_WAIT).min(Instant::from_std(deadline));
    loop {
        w.sync(ws).await;
        if !w.tracker.in_flight() || !acks_open {
            break;
        }
        // Woken at least every `POLL` to rescan and re-send what is overdue.
        let wake = (Instant::now() + POLL).min(until);
        match tokio::time::timeout_at(wake, w.io.acks.recv()).await {
            Ok(Some(ack)) => w.on_ack(ws, ack).await,
            Ok(None) => break,
            Err(_) if wake >= until => break,
            Err(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "local_memory_tests.rs"]
mod tests;
