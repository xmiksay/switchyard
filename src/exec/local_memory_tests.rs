//! `local_memory.rs`'s tests: a real directory, the watcher driven through its channels.

use std::collections::BTreeMap;

use super::*;
use crate::agent::memory::MemoryRefusal;
use crate::exec::TestDir;
use crate::runner::protocol::{MemoryAck, MemoryChange, MemoryFileJob, MemoryOutcome, MemorySync};

const DIR: &str = ".claude/memory";

fn job() -> MemoryJob {
    MemoryJob {
        files: BTreeMap::from([(
            "deploy".to_owned(),
            MemoryFileJob {
                version: 1,
                content: "# Deploy\nfirst".into(),
            },
        )]),
        index: "# Agent memory\n".into(),
        instruction: String::new(),
        max_files: 10,
        max_bytes: 1000,
    }
}

struct Rig {
    _dir: TestDir,
    ws: Workspace,
    syncs: mpsc::UnboundedReceiver<MemorySync>,
    acks: mpsc::UnboundedSender<MemoryAck>,
    lines: mpsc::Receiver<OutputLine>,
}

fn rig() -> (Rig, MemoryWatch) {
    let dir = TestDir::new("sy-mem");
    let ws = Workspace::create(&dir.0, uuid::Uuid::new_v4()).unwrap();
    ws.write_file(&format!("{DIR}/deploy.md"), "# Deploy\nfirst")
        .unwrap();
    ws.write_file(&format!("{DIR}/MEMORY.md"), "# Agent memory\n")
        .unwrap();
    let (sync_tx, syncs) = mpsc::unbounded_channel();
    let (acks, ack_rx) = mpsc::unbounded_channel();
    let (line_tx, lines) = mpsc::channel(16);
    let io = MemoryIo {
        syncs: sync_tx,
        acks: ack_rx,
    };
    let w = MemoryWatch::new(
        DIR.into(),
        &job(),
        io,
        Some(line_tx),
        vec!["hunter2-secret".into()],
    );
    let r = Rig {
        _dir: dir,
        ws,
        syncs,
        acks,
        lines,
    };
    (r, w)
}

/// A lease deadline that never cuts the final sweep short.
fn far() -> std::time::Instant {
    std::time::Instant::now() + Duration::from_secs(600)
}

async fn next(syncs: &mut mpsc::UnboundedReceiver<MemorySync>) -> MemorySync {
    tokio::time::timeout(Duration::from_secs(5), syncs.recv())
        .await
        .expect("a sync in time")
        .expect("open")
}

fn stored(s: &MemorySync, version: i64, content: Option<&str>) -> MemoryAck {
    MemoryAck {
        seq: s.seq,
        file: s.file.clone(),
        outcome: MemoryOutcome::Stored {
            version,
            conflict: false,
            content: content.map(str::to_owned),
        },
    }
}

/// Writes `ws/<DIR>/<name>` through a temporary file and a rename, as an editor or the fake CLI.
fn put(ws: &Workspace, name: &str, text: &str) {
    let dir = ws.ws().join(DIR);
    std::fs::write(dir.join(".tmp"), text).unwrap();
    std::fs::rename(dir.join(".tmp"), dir.join(name)).unwrap();
}

#[tokio::test]
async fn writes_renames_and_deletes_each_go_up_once() {
    let (mut r, w) = rig();
    let (done_tx, done_rx) = oneshot::channel();
    let ws = &r.ws;
    let syncs = &mut r.syncs;
    let acks = r.acks.clone();
    let lines = &mut r.lines;
    let drive = async move {
        // A rename into place.
        put(ws, "notes.md", "# Notes\nkey hunter2-secret");
        let s = next(syncs).await;
        assert_eq!((s.file.as_str(), s.base), ("notes", None));
        assert_eq!(
            s.change,
            MemoryChange::Put {
                content: "# Notes\nkey ***".into()
            }
        );
        acks.send(stored(&s, 1, None)).unwrap();
        // A plain write of the stored file; the masked text was written back meanwhile.
        std::fs::write(ws.ws().join(DIR).join("deploy.md"), "# Deploy\nsecond").unwrap();
        let s = next(syncs).await;
        assert_eq!((s.file.as_str(), s.base), ("deploy", Some(1)));
        let merged = "# Deploy\n<<<<<<< stored\nx\n=======\nsecond\n>>>>>>> run r\n";
        acks.send(stored(&s, 3, Some(merged))).unwrap();
        // A delete.
        tokio::time::sleep(Duration::from_millis(500)).await;
        std::fs::remove_file(ws.ws().join(DIR).join("notes.md")).unwrap();
        let s = next(syncs).await;
        assert_eq!((s.file.as_str(), s.change.op()), ("notes", "delete"));
        acks.send(MemoryAck {
            seq: s.seq,
            file: s.file.clone(),
            outcome: MemoryOutcome::Deleted { version: 2 },
        })
        .unwrap();
        // The index edited: refused locally, never sent.
        std::fs::write(ws.ws().join(DIR).join("MEMORY.md"), "# mine\n").unwrap();
        let line = tokio::time::timeout(Duration::from_secs(5), lines.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(line.stream, Stream::Stderr);
        assert_eq!(line.line, "memory: refused MEMORY.md: generated_index");
        let _ = done_tx.send(());
    };
    tokio::join!(run(ws, w, done_rx, far()), drive);
    let read = |n: &str| std::fs::read_to_string(r.ws.ws().join(DIR).join(n)).unwrap();
    assert_eq!(
        read("deploy.md"),
        "# Deploy\n<<<<<<< stored\nx\n=======\nsecond\n>>>>>>> run r\n"
    );
    assert!(read(REFUSED_FILE).starts_with("MEMORY.md: generated_index ("));
    assert!(r.syncs.try_recv().is_err(), "nothing else went up");
}

#[tokio::test]
async fn polling_and_the_final_sweep_wait_for_the_acks() {
    let (mut r, w) = rig();
    let (done_tx, done_rx) = oneshot::channel();
    // Written just before the process ends: the final sweep sends it and waits for its ack.
    put(&r.ws, "late.md", "no heading");
    let _ = done_tx.send(());
    let acks = r.acks.clone();
    let syncs = &mut r.syncs;
    let answer = async move {
        let s = next(syncs).await;
        assert_eq!(s.file, "late");
        acks.send(MemoryAck {
            seq: s.seq,
            file: s.file.clone(),
            outcome: MemoryOutcome::Refused {
                reason: MemoryRefusal::BadH1,
                message: "line 1 must be".into(),
            },
        })
        .unwrap();
    };
    tokio::join!(watch(&r.ws, w, done_rx, false, far()), answer);
    let refused = std::fs::read_to_string(r.ws.ws().join(DIR).join(REFUSED_FILE)).unwrap();
    assert_eq!(refused, "late.md: bad_h1 (line 1 must be)\n");
    // Polling alone (no inotify) notices a change too.
    let (mut r, w) = rig();
    let (done_tx, done_rx) = oneshot::channel();
    let syncs = &mut r.syncs;
    let ws = &r.ws;
    let acks = r.acks.clone();
    let drive = async move {
        put(ws, "polled.md", "# Polled\n");
        let s = next(syncs).await;
        assert_eq!(s.file, "polled");
        acks.send(stored(&s, 1, None)).unwrap();
        let _ = done_tx.send(());
    };
    tokio::join!(watch(ws, w, done_rx, false, far()), drive);
}

#[tokio::test]
async fn the_final_sweep_ends_by_the_lease_deadline() {
    let (mut r, w) = rig();
    let (done_tx, done_rx) = oneshot::channel();
    put(&r.ws, "late.md", "# Late\n");
    let _ = done_tx.send(());
    let started = std::time::Instant::now();
    let deadline = started + Duration::from_millis(300);
    // Nobody answers: the sweep gives up at the deadline, not after `FINAL_WAIT`.
    watch(&r.ws, w, done_rx, false, deadline).await;
    assert!(started.elapsed() < FINAL_WAIT);
    assert_eq!(next(&mut r.syncs).await.file, "late");
}

#[tokio::test]
async fn an_unanswered_sync_is_sent_again_after_the_ack_timeout() {
    let (mut r, mut w) = rig();
    w.ack_timeout = Duration::from_millis(300);
    let (done_tx, done_rx) = oneshot::channel();
    put(&r.ws, "lost.md", "# Lost\n");
    let _ = done_tx.send(());
    let acks = r.acks.clone();
    let syncs = &mut r.syncs;
    let answer = async move {
        let first = next(syncs).await;
        // Its ack is lost; the same sync comes again once overdue, and that one is answered.
        let again = next(syncs).await;
        assert_eq!(again, first);
        acks.send(stored(&again, 1, None)).unwrap();
    };
    tokio::join!(watch(&r.ws, w, done_rx, false, far()), answer);
}
