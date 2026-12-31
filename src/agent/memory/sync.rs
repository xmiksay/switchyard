//! The runner's half of a run's memory sync (issue #65), pure: what the memory directory holds
//! now ([`Tracker::scan`] over a listing), against what the server stored, becomes the `memory`
//! frames to send; each `memory_ack` ([`Tracker::on_ack`]) moves the stored state on. How the
//! directory is listed and watched is the executor's (`exec::local_memory`).
//!
//! - **Up only** (Rozhodnutí #65/6): a file that differs from its stored state is sent (`put`
//!   with its content, or `delete`), its base the version it came from. The one write down is an
//!   ack's text that differs from the local file (a merge, masking): [`Effect::WriteBack`].
//! - **One in flight per file:** a file changed while its sync waits for its ack is looked at
//!   again after the ack, from the new base — the caller rescans after every ack. A sync whose
//!   ack does not come (lost while the runner reconnected) is sent again with its own `seq`
//!   ([`Tracker::resend_overdue`]); the server answers a repeated `seq` with the ack it already
//!   gave, applying nothing twice.
//! - **A write-back moves the base:** a merged or masked text becomes the next sync's base only
//!   once it is in the file ([`Tracker::wrote_back`]). Skipped (the agent wrote the file again
//!   first), the base stays the version the agent's text came from, so its next put is stale and
//!   merges again instead of overwriting the other side's body.
//! - **Ignored:** dot-files (`.refused`, an editor's temporaries), anything not `*.md`; a changed
//!   `MEMORY.md` is reported `generated_index` once per content and never sent.
//! - **Refused without a round trip:** a bad name (`bad_slug`), a file the server would refuse
//!   `too_large` (over `max_bytes` and larger than its stored text — the server lets a file shrink
//!   back towards the limit — or over the per-file cap), not UTF-8 text, not a regular file or
//!   not readable (`not_text`). A refused state is not sent again until the file changes.
//! - **Masked** with the run's secrets before it leaves; masked text is written back like a merge.
//! - **`internal` is retried:** the server could not store the sync (a transient failure), so it
//!   stays in flight under a new `seq` and is sent again after the ack timeout, up to
//!   [`INTERNAL_RETRIES`] times; every other refusal is final until the file changes.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub use super::seen::{Seen, Sig, sig};
use super::{INDEX_FILE, MAX_MEMORY_BYTES, MemoryRefusal, valid_file};
use crate::command::output::mask_text;
use crate::runner::protocol::{MemoryAck, MemoryChange, MemoryJob, MemoryOutcome, MemorySync};

/// The `.refused` file keeps the last this many lines.
const REFUSED_LINES: usize = 100;

/// A sync the server refused `internal` (it could not store it) is sent again this many times,
/// each after the ack timeout, before it is refused like any other reason.
pub const INTERNAL_RETRIES: u32 = 3;

/// What the caller does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A `memory` frame for the server.
    Send(MemorySync),
    /// Writes the stored `content` to `<file>.md` — only if the file still is what was sent
    /// (`expect`: its fingerprint, `None` absent); a newer local write goes up instead. Once
    /// written, the caller reports [`Tracker::wrote_back`] with `version`.
    WriteBack {
        file: String,
        content: String,
        expect: Option<Sig>,
        version: i64,
    },
    /// A refused write: `line` for `.refused`, `event` for the run's stderr.
    Refused { line: String, event: String },
}

struct InFlight {
    /// What was sent, to send again when its ack is overdue.
    sync: MemorySync,
    sent: Instant,
    /// The local file's fingerprint when it was sent (`None`: a delete).
    local: Option<Sig>,
    /// What was sent, when masking changed it (it is then written back).
    masked: Option<String>,
}

#[derive(Default)]
struct FileState {
    /// The stored version the next sync's base is.
    version: Option<i64>,
    /// The fingerprint of the stored text as the local file holds it (`None`: absent).
    stored: Option<Sig>,
    /// The stored text's size on the server (0: absent) — what the server's limit compares to.
    stored_bytes: u64,
    in_flight: Option<InFlight>,
    /// The local state last refused, not sent again until it changes.
    refused: Option<Option<Sig>>,
    /// `internal` refusals of this file in a row, each retried ([`INTERNAL_RETRIES`]).
    internal: u32,
}

pub struct Tracker {
    max_bytes: u64,
    /// How many bytes a listing reads: past `max_bytes` and every snapshot file ([`Self::new`]).
    read_cap: u64,
    secrets: Vec<String>,
    index: Sig,
    next_seq: u64,
    files: BTreeMap<String, FileState>,
    /// Names refused before they reach a file's state (a bad name, the index): the content last
    /// reported.
    reported: BTreeMap<String, Sig>,
    refused_lines: Vec<String>,
}

impl Tracker {
    /// The state the runtime wrote the workspace in: every file of `job` as stored.
    pub fn new(job: &MemoryJob, secrets: Vec<String>) -> Self {
        let files = job
            .files
            .iter()
            .map(|(file, f)| {
                let st = FileState {
                    version: Some(f.version),
                    stored: Some(sig(&f.content)),
                    stored_bytes: f.content.len() as u64,
                    ..FileState::default()
                };
                (file.clone(), st)
            })
            .collect();
        // A stored file may be larger than `max_bytes` (a merge passes it): read whole, its
        // fingerprint matches the stored one and it is never refused unless the agent changes it.
        let largest = job.files.values().map(|f| f.content.len() as u64).max();
        Self {
            max_bytes: job.max_bytes,
            read_cap: largest.unwrap_or(0).max(job.max_bytes).saturating_add(1),
            secrets,
            index: sig(&job.index),
            next_seq: 1,
            files,
            reported: BTreeMap::new(),
            refused_lines: Vec::new(),
        }
    }

    /// How many bytes of a file a listing must read: one past the limit shows it is over, and
    /// every file as stored — at the run's start or since, a merge coming back larger — is read
    /// whole.
    pub fn read_limit(&self) -> u64 {
        self.read_cap
    }

    /// Whether a sync still waits for its ack.
    pub fn in_flight(&self) -> bool {
        self.files.values().any(|f| f.in_flight.is_some())
    }

    /// The `.refused` file's text.
    pub fn refused_text(&self) -> String {
        self.refused_lines
            .iter()
            .map(|l| format!("{l}\n"))
            .collect()
    }

    fn refuse(&mut self, name: &str, reason: MemoryRefusal, message: &str) -> Effect {
        let line = format!("{name}: {} ({message})", reason.as_str());
        self.refused_lines.push(line.clone());
        let over = self.refused_lines.len().saturating_sub(REFUSED_LINES);
        self.refused_lines.drain(..over);
        Effect::Refused {
            line,
            event: format!("memory: refused {name}: {}", reason.as_str()),
        }
    }

    /// Compares a listing of the directory (file name → entry) with the stored state.
    pub fn scan(&mut self, listing: BTreeMap<String, Seen>) -> Vec<Effect> {
        let mut out = Vec::new();
        let mut present: BTreeMap<String, Seen> = BTreeMap::new();
        for (name, seen) in listing {
            let Some(slug) = name.strip_suffix(".md") else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let s = seen.sig();
            let reason = if name == INDEX_FILE {
                (s != self.index).then_some(MemoryRefusal::GeneratedIndex)
            } else if !valid_file(slug) {
                Some(MemoryRefusal::BadSlug)
            } else {
                present.insert(slug.to_owned(), seen);
                continue;
            };
            let Some(reason) = reason else { continue };
            if self.reported.get(&name) != Some(&s) {
                self.reported.insert(name.clone(), s);
                out.push(self.refuse(&name, reason, reason.message()));
            }
        }
        let names: BTreeSet<String> = present.keys().chain(self.files.keys()).cloned().collect();
        for file in names {
            if let Some(e) = self.look_at(&file, present.get(&file)) {
                out.push(e);
            }
        }
        out
    }

    fn look_at(&mut self, file: &str, seen: Option<&Seen>) -> Option<Effect> {
        let local = seen.map(Seen::sig);
        let (base, stored_bytes) = {
            let st = self.files.entry(file.to_owned()).or_default();
            if st.in_flight.is_some() {
                return None;
            }
            if local == st.stored {
                st.refused = None;
                return None;
            }
            if st.refused == Some(local) {
                return None;
            }
            (st.version, st.stored_bytes)
        };
        let (change, masked) = match seen {
            None => (MemoryChange::Delete, None),
            Some(seen) => match self.text_of(seen, stored_bytes) {
                Ok(text) => {
                    let content = mask_text(&text, &self.secrets);
                    let masked = (content != text).then(|| content.clone());
                    (MemoryChange::Put { content }, masked)
                }
                Err((reason, message)) => {
                    if let Some(st) = self.files.get_mut(file) {
                        st.refused = Some(local);
                    }
                    return Some(self.refuse(&format!("{file}.md"), reason, message));
                }
            },
        };
        let seq = self.next_seq;
        self.next_seq += 1;
        let sync = MemorySync {
            seq,
            file: file.to_owned(),
            base,
            change,
        };
        if let Some(st) = self.files.get_mut(file) {
            st.in_flight = Some(InFlight {
                sync: sync.clone(),
                sent: Instant::now(),
                local,
                masked,
            });
        }
        Some(Effect::Send(sync))
    }

    /// Sends again every sync whose ack has not come within `after` of `now`, unchanged — the
    /// same `seq`, so the server answers it with the ack it gave, if it gave one.
    pub fn resend_overdue(&mut self, now: Instant, after: Duration) -> Vec<Effect> {
        let mut out = Vec::new();
        for st in self.files.values_mut() {
            if let Some(f) = st.in_flight.as_mut()
                && now.saturating_duration_since(f.sent) >= after
            {
                f.sent = now;
                out.push(Effect::Send(f.sync.clone()));
            }
        }
        out
    }

    /// A [`Effect::WriteBack`] reached the file: its stored `version` is the next base.
    pub fn wrote_back(&mut self, file: &str, version: i64) {
        if let Some(st) = self.files.get_mut(file) {
            st.version = Some(version);
        }
    }

    /// The text to send, or the refusal and its message. `too_large` mirrors the server's rule
    /// (`store::memory_write`): a file over `max_bytes` passes as long as it does not grow past
    /// its stored size (other files unchanged, the agent's total does not grow either).
    fn text_of(
        &self,
        seen: &Seen,
        stored_bytes: u64,
    ) -> Result<String, (MemoryRefusal, &'static str)> {
        let refusal = |r: MemoryRefusal| (r, r.message());
        match seen {
            Seen::File { size, .. }
                if *size > MAX_MEMORY_BYTES || (*size > self.max_bytes && *size > stored_bytes) =>
            {
                Err(refusal(MemoryRefusal::TooLarge))
            }
            Seen::File { data, .. } => match std::str::from_utf8(data) {
                Ok(t) if !t.contains('\0') => Ok(t.to_owned()),
                _ => Err(refusal(MemoryRefusal::NotText)),
            },
            Seen::Other => Err(refusal(MemoryRefusal::NotText)),
            Seen::Unreadable => Err((MemoryRefusal::NotText, "the runner could not read the file")),
        }
    }

    /// The server's answer to one sync. An ack the tracker does not wait for is ignored.
    pub fn on_ack(&mut self, ack: MemoryAck) -> Vec<Effect> {
        let Some(st) = self.files.get_mut(&ack.file) else {
            return Vec::new();
        };
        if st.in_flight.as_ref().is_none_or(|f| f.sync.seq != ack.seq) {
            return Vec::new();
        }
        let Some(flight) = st.in_flight.take() else {
            return Vec::new();
        };
        match ack.outcome {
            MemoryOutcome::Stored {
                version, content, ..
            } => {
                st.refused = None;
                st.internal = 0;
                match content.or(flight.masked) {
                    // The base moves only once the text is in the file (`wrote_back`).
                    Some(content) => {
                        st.stored = Some(sig(&content));
                        st.stored_bytes = content.len() as u64;
                        // A merge may come back larger than anything read so far: the untouched
                        // file must still be read whole, or its fingerprint never matches.
                        self.read_cap = self.read_cap.max(st.stored_bytes.saturating_add(1));
                        vec![Effect::WriteBack {
                            file: ack.file,
                            content,
                            expect: flight.local,
                            version,
                        }]
                    }
                    None => {
                        st.version = Some(version);
                        st.stored = flight.local;
                        if let MemoryChange::Put { content } = &flight.sync.change {
                            st.stored_bytes = content.len() as u64;
                        }
                        Vec::new()
                    }
                }
            }
            MemoryOutcome::Deleted { version } => {
                // Version 0: the server had no such file — the next put creates it.
                st.version = (version > 0).then_some(version);
                st.stored = None;
                st.stored_bytes = 0;
                st.refused = None;
                st.internal = 0;
                Vec::new()
            }
            // Transient: in flight again under a new `seq` (the old one's ack is the refusal),
            // so `resend_overdue` sends it after the ack timeout — never a tight loop.
            MemoryOutcome::Refused {
                reason: MemoryRefusal::Internal,
                ..
            } if st.internal < INTERNAL_RETRIES => {
                st.internal += 1;
                let mut sync = flight.sync;
                sync.seq = self.next_seq;
                self.next_seq += 1;
                st.in_flight = Some(InFlight {
                    sync,
                    sent: Instant::now(),
                    ..flight
                });
                Vec::new()
            }
            MemoryOutcome::Refused { reason, message } => {
                st.internal = 0;
                st.refused = Some(flight.local);
                vec![self.refuse(&format!("{}.md", ack.file), reason, &message)]
            }
        }
    }
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
