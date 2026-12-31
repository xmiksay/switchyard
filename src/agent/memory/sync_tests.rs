//! `sync.rs`'s unit tests.

use super::*;
use crate::runner::protocol::MemoryFileJob;

fn job() -> MemoryJob {
    MemoryJob {
        files: BTreeMap::from([(
            "deploy".to_owned(),
            MemoryFileJob {
                version: 3,
                content: "# Deploy\nfirst".into(),
            },
        )]),
        index: "# Agent memory\n".into(),
        instruction: "x".into(),
        max_files: 10,
        max_bytes: 64,
    }
}

fn file(text: &str) -> Seen {
    Seen::File {
        data: text.as_bytes().to_vec(),
        size: text.len() as u64,
    }
}

/// The listing as prepared: the stored files and the index.
fn listing(extra: &[(&str, Seen)]) -> BTreeMap<String, Seen> {
    let mut l = BTreeMap::from([
        ("deploy.md".to_owned(), file("# Deploy\nfirst")),
        ("MEMORY.md".to_owned(), file("# Agent memory\n")),
    ]);
    for (name, seen) in extra {
        l.insert((*name).to_owned(), seen.clone());
    }
    l
}

fn sends(effects: &[Effect]) -> Vec<&MemorySync> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(s) => Some(s),
            _ => None,
        })
        .collect()
}

fn refused(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Refused { event, .. } => Some(event.as_str()),
            _ => None,
        })
        .collect()
}

fn ack(seq: u64, file: &str, outcome: MemoryOutcome) -> MemoryAck {
    MemoryAck {
        seq,
        file: file.into(),
        outcome,
    }
}

fn stored(version: i64, content: Option<&str>) -> MemoryOutcome {
    MemoryOutcome::Stored {
        version,
        conflict: false,
        content: content.map(str::to_owned),
    }
}

#[test]
fn the_prepared_workspace_sends_nothing() {
    let mut t = Tracker::new(&job(), Vec::new());
    assert!(t.scan(listing(&[])).is_empty());
    assert!(!t.in_flight());
}

#[test]
fn a_change_goes_up_once_from_its_base_and_coalesces_while_in_flight() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nsecond"))]));
    let s = sends(&e);
    assert_eq!(s.len(), 1);
    assert_eq!(
        (s[0].seq, s[0].file.as_str(), s[0].base),
        (1, "deploy", Some(3))
    );
    assert_eq!(
        s[0].change,
        MemoryChange::Put {
            content: "# Deploy\nsecond".into()
        }
    );
    // Changed again while in flight: nothing until the ack.
    assert!(
        t.scan(listing(&[("deploy.md", file("# Deploy\nthird"))]))
            .is_empty()
    );
    assert!(t.in_flight());
    assert!(t.on_ack(ack(1, "deploy", stored(4, None))).is_empty());
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nthird"))]));
    let s = sends(&e);
    assert_eq!((s[0].seq, s[0].base), (2, Some(4)));
    assert!(t.on_ack(ack(2, "deploy", stored(5, None))).is_empty());
    assert!(
        t.scan(listing(&[("deploy.md", file("# Deploy\nthird"))]))
            .is_empty()
    );
    // An unexpected ack (wrong seq, unknown file) is ignored.
    assert!(t.on_ack(ack(9, "deploy", stored(9, None))).is_empty());
    assert!(t.on_ack(ack(1, "nope", stored(9, None))).is_empty());
}

#[test]
fn a_new_file_and_a_delete() {
    let mut t = Tracker::new(&job(), Vec::new());
    let mut l = listing(&[("notes.md", file("# Notes\n"))]);
    l.remove("deploy.md");
    let e = t.scan(l.clone());
    let s = sends(&e);
    assert_eq!(s.len(), 2);
    assert_eq!((s[0].file.as_str(), s[0].base), ("deploy", Some(3)));
    assert_eq!(s[0].change, MemoryChange::Delete);
    assert_eq!((s[1].file.as_str(), s[1].base), ("notes", None));
    t.on_ack(ack(
        s[0].seq,
        "deploy",
        MemoryOutcome::Deleted { version: 4 },
    ));
    t.on_ack(ack(s[1].seq, "notes", stored(1, None)));
    assert!(t.scan(l.clone()).is_empty());
    // Re-created after the tombstone: from the tombstone's version.
    l.insert("deploy.md".into(), file("# Again\n"));
    let e = t.scan(l);
    assert_eq!(sends(&e)[0].base, Some(4));
}

#[test]
fn ignored_names_and_local_refusals() {
    let mut t = Tracker::new(&job(), Vec::new());
    let big = "x".repeat(70);
    let e = t.scan(listing(&[
        (".refused", file("whatever")),
        (".tmp.md", file("# t\n")),
        ("notes.txt", file("x")),
        ("Bad Name.md", file("# b\n")),
        ("big.md", file(&big)),
        ("bin.md", file("# b\n\u{0}")),
        ("link.md", Seen::Other),
        ("MEMORY.md", file("# edited\n")),
    ]));
    assert!(sends(&e).is_empty(), "{e:?}");
    assert_eq!(
        refused(&e),
        [
            "memory: refused Bad Name.md: bad_slug",
            "memory: refused MEMORY.md: generated_index",
            "memory: refused big.md: too_large",
            "memory: refused bin.md: not_text",
            "memory: refused link.md: not_text",
        ]
    );
    let text = t.refused_text();
    assert!(
        text.contains("big.md: too_large (the agent's memory would exceed"),
        "{text}"
    );
    assert_eq!(text.lines().count(), 5);
    // Reported once per content.
    let again = t.scan(listing(&[
        ("Bad Name.md", file("# b\n")),
        ("big.md", file(&big)),
        ("MEMORY.md", file("# edited\n")),
    ]));
    assert!(again.is_empty(), "{again:?}");
    // Fixed: sent.
    let e = t.scan(listing(&[("big.md", file("# Big\nsmall now"))]));
    assert_eq!(sends(&e)[0].file, "big");
}

#[test]
fn a_server_refusal_is_reported_and_not_resent_until_the_file_changes() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", file("no heading"))]));
    let seq = sends(&e)[0].seq;
    let e = t.on_ack(ack(
        seq,
        "deploy",
        MemoryOutcome::Refused {
            reason: MemoryRefusal::BadH1,
            message: "line 1 must be".into(),
        },
    ));
    assert_eq!(refused(&e), ["memory: refused deploy.md: bad_h1"]);
    assert!(
        t.refused_text()
            .contains("deploy.md: bad_h1 (line 1 must be)")
    );
    assert!(
        t.scan(listing(&[("deploy.md", file("no heading"))]))
            .is_empty()
    );
    let e = t.scan(listing(&[("deploy.md", file("# Fixed\n"))]));
    assert_eq!(sends(&e)[0].base, Some(3));
}

#[test]
fn stored_text_that_differs_is_written_back_and_not_sent_again() {
    let mut t = Tracker::new(&job(), Vec::new());
    let mine = "# Deploy\nmine";
    let e = t.scan(listing(&[("deploy.md", file(mine))]));
    let seq = sends(&e)[0].seq;
    let merged = "# Deploy\n<<<<<<< stored\nother\n=======\nmine\n>>>>>>> run x\n";
    let e = t.on_ack(ack(seq, "deploy", stored(5, Some(merged))));
    assert_eq!(
        e,
        [Effect::WriteBack {
            file: "deploy".into(),
            content: merged.into(),
            expect: Some(sig(mine)),
            version: 5,
        }]
    );
    t.wrote_back("deploy", 5);
    // The written-back file is the stored state: its echo is not sent.
    assert!(t.scan(listing(&[("deploy.md", file(merged))])).is_empty());
    // A stale delete the server kept: the file comes back.
    let mut l = listing(&[]);
    l.remove("deploy.md");
    let e = t.scan(l);
    assert_eq!(
        sends(&e)[0].base,
        Some(5),
        "the written-back version is the base"
    );
    let seq = sends(&e)[0].seq;
    let e = t.on_ack(ack(seq, "deploy", stored(6, Some("# Newer\n"))));
    assert!(matches!(&e[..], [Effect::WriteBack { expect: None, .. }]));
}

#[test]
fn content_is_masked_before_it_leaves_and_the_masked_text_written_back() {
    let mut t = Tracker::new(&job(), vec!["hunter2-secret".into()]);
    let e = t.scan(listing(&[(
        "deploy.md",
        file("# Deploy\nkey hunter2-secret"),
    )]));
    let s = sends(&e);
    assert_eq!(
        s[0].change,
        MemoryChange::Put {
            content: "# Deploy\nkey ***".into()
        }
    );
    let e = t.on_ack(ack(s[0].seq, "deploy", stored(4, None)));
    assert!(
        matches!(&e[..], [Effect::WriteBack { content, .. }] if content == "# Deploy\nkey ***"),
        "{e:?}"
    );
    assert!(
        t.scan(listing(&[("deploy.md", file("# Deploy\nkey ***"))]))
            .is_empty()
    );
}

#[test]
fn a_merge_not_written_back_keeps_the_old_base_so_the_next_put_merges_again() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nmine"))]));
    let seq = sends(&e)[0].seq;
    let merged = "# Deploy\n<<<<<<< stored\nother\n=======\nmine\n>>>>>>> run x\n";
    let e = t.on_ack(ack(seq, "deploy", stored(5, Some(merged))));
    assert!(matches!(&e[..], [Effect::WriteBack { version: 5, .. }]));
    // The agent wrote the file again before the ack: the write-back was skipped (no
    // `wrote_back`), so the newer text goes up from the version it came from, stale.
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nmine, later"))]));
    assert_eq!(sends(&e)[0].base, Some(3), "never the merged version");
}

#[test]
fn an_overdue_sync_is_sent_again_with_its_own_seq() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nsecond"))]));
    let first = sends(&e)[0].clone();
    let wait = Duration::from_secs(10);
    assert!(t.resend_overdue(Instant::now(), wait).is_empty(), "not yet");
    let later = Instant::now() + wait;
    let again = t.resend_overdue(later, wait);
    assert_eq!(sends(&again), [&first], "the same sync, the same seq");
    assert!(
        t.resend_overdue(later, wait).is_empty(),
        "the clock restarts"
    );
    assert!(
        t.on_ack(ack(first.seq, "deploy", stored(4, None)))
            .is_empty()
    );
    assert!(!t.in_flight());
    assert!(t.resend_overdue(later + wait, wait).is_empty());
}

#[test]
fn the_refused_file_keeps_its_last_lines() {
    let mut t = Tracker::new(&job(), Vec::new());
    for i in 0..(REFUSED_LINES + 5) {
        t.scan(listing(&[("MEMORY.md", file(&format!("# edit {i}\n")))]));
    }
    let text = t.refused_text();
    assert_eq!(text.lines().count(), REFUSED_LINES);
}

#[test]
fn an_internal_refusal_is_retried_after_the_ack_timeout_then_refused() {
    let internal = || MemoryOutcome::Refused {
        reason: MemoryRefusal::Internal,
        message: "the server could not store it".into(),
    };
    let mut t = Tracker::new(&job(), Vec::new());
    let local = listing(&[("deploy.md", file("# Deploy\nsecond"))]);
    let e = t.scan(local.clone());
    let mut seq = sends(&e)[0].seq;
    let wait = Duration::from_secs(10);
    for _ in 0..INTERNAL_RETRIES {
        let e = t.on_ack(ack(seq, "deploy", internal()));
        assert!(e.is_empty(), "no refusal reported yet: {e:?}");
        assert!(t.in_flight(), "still in flight, waiting to be sent again");
        assert!(t.scan(local.clone()).is_empty(), "no tight loop");
        let again = t.resend_overdue(Instant::now() + wait, wait);
        let sync = sends(&again)[0];
        assert!(
            sync.seq > seq,
            "a new seq: the old one's ack is the refusal"
        );
        assert_eq!(sync.base, Some(3));
        seq = sync.seq;
    }
    let e = t.on_ack(ack(seq, "deploy", internal()));
    assert_eq!(refused(&e), ["memory: refused deploy.md: internal"]);
    assert!(!t.in_flight());
    assert!(t.scan(local).is_empty(), "refused until the file changes");
}

#[test]
fn a_stored_ack_resets_the_internal_retries() {
    let internal = || MemoryOutcome::Refused {
        reason: MemoryRefusal::Internal,
        message: "x".into(),
    };
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nsecond"))]));
    let seq = sends(&e)[0].seq;
    t.on_ack(ack(seq, "deploy", internal()));
    let wait = Duration::from_secs(10);
    let seq = sends(&t.resend_overdue(Instant::now() + wait, wait))[0].seq;
    assert!(t.on_ack(ack(seq, "deploy", stored(4, None))).is_empty());
    // A fresh change starts a fresh budget of retries.
    let e = t.scan(listing(&[("deploy.md", file("# Deploy\nthird"))]));
    let mut seq = sends(&e)[0].seq;
    for _ in 0..INTERNAL_RETRIES {
        assert!(t.on_ack(ack(seq, "deploy", internal())).is_empty());
        seq = sends(&t.resend_overdue(Instant::now() + wait, wait))[0].seq;
    }
}

#[path = "sync_tests_edges.rs"]
mod edges;
