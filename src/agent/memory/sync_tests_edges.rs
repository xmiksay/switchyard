//! `sync.rs`'s edge cases (issue #65): a stored file larger than `max_bytes` (at the start or
//! merged since), a delete of nothing, a file the runner cannot read.

use super::*;

/// A listing entry as `scan_dir` reads it: at most `limit` bytes of `text`.
fn read(text: &str, limit: u64) -> Seen {
    let data = text.as_bytes();
    let cut = usize::try_from(limit).unwrap_or(usize::MAX).min(data.len());
    Seen::File {
        data: data[..cut].to_vec(),
        size: data.len() as u64,
    }
}

#[test]
fn a_stored_file_over_max_bytes_is_left_alone_until_the_agent_changes_it() {
    // A merge may store a file past `max_bytes` (64 here).
    let big = format!("# Big\n{}", "x".repeat(200));
    let mut j = job();
    j.files.insert(
        "big".into(),
        MemoryFileJob {
            version: 7,
            content: big.clone(),
        },
    );
    let mut t = Tracker::new(&j, Vec::new());
    assert!(t.read_limit() > big.len() as u64, "read whole");
    let limit = t.read_limit();
    let e = t.scan(listing(&[("big.md", read(&big, limit))]));
    assert!(e.is_empty(), "no spurious too_large: {e:?}");
    // Changed by the agent, it is over the limit like any other file.
    let changed = format!("{big}y");
    let e = t.scan(listing(&[("big.md", read(&changed, limit))]));
    assert_eq!(refused(&e), ["memory: refused big.md: too_large"]);
}

#[test]
fn a_delete_of_nothing_then_a_create_sends_no_base() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("notes.md", file("# Notes\n"))]));
    let seq = sends(&e)[0].seq;
    t.on_ack(ack(seq, "notes", stored(1, None)));
    // Deleted locally; the server had lost the file (a person deleted it meanwhile, say):
    // it answers version 0.
    let e = t.scan(listing(&[]));
    let s = sends(&e);
    assert_eq!(s[0].change, MemoryChange::Delete);
    t.on_ack(ack(
        s[0].seq,
        "notes",
        MemoryOutcome::Deleted { version: 0 },
    ));
    let e = t.scan(listing(&[("notes.md", file("# Notes\nagain"))]));
    assert_eq!(sends(&e)[0].base, None, "a create, not a stale put");
}

#[test]
fn a_merge_coming_back_larger_is_read_whole_and_may_shrink_over_the_limit() {
    // `max_bytes` is 64; a merge stores more and the read cap follows it.
    let mut t = Tracker::new(&job(), Vec::new());
    let mine = "# Deploy\nmine";
    let e = t.scan(listing(&[("deploy.md", file(mine))]));
    let seq = sends(&e)[0].seq;
    let merged = format!("# Deploy\n{}", "m".repeat(300));
    let e = t.on_ack(ack(seq, "deploy", stored(4, Some(&merged))));
    assert_eq!(e.len(), 1, "written back: {e:?}");
    t.wrote_back("deploy", 4);
    assert!(t.read_limit() > merged.len() as u64, "read whole");
    let limit = t.read_limit();
    // Untouched: nothing to send, no spurious too_large.
    let e = t.scan(listing(&[("deploy.md", read(&merged, limit))]));
    assert!(e.is_empty(), "{e:?}");
    // Shrunk but still over `max_bytes`: the server takes it (the total does not grow).
    let shrunk = format!("# Deploy\n{}", "m".repeat(200));
    let e = t.scan(listing(&[("deploy.md", read(&shrunk, limit))]));
    let s = sends(&e);
    assert_eq!(s.len(), 1, "{e:?}");
    assert_eq!(s[0].base, Some(4));
    t.on_ack(ack(s[0].seq, "deploy", stored(5, None)));
    // Grown past what is stored now: refused like the server would.
    let grown = format!("{shrunk}m");
    let e = t.scan(listing(&[("deploy.md", read(&grown, limit))]));
    assert_eq!(refused(&e), ["memory: refused deploy.md: too_large"]);
}

#[test]
fn an_unreadable_file_is_refused_never_deleted() {
    let mut t = Tracker::new(&job(), Vec::new());
    let e = t.scan(listing(&[("deploy.md", Seen::Unreadable)]));
    assert!(sends(&e).is_empty(), "no delete: {e:?}");
    assert_eq!(refused(&e), ["memory: refused deploy.md: not_text"]);
    assert!(
        t.refused_text()
            .contains("deploy.md: not_text (the runner could not read the file)")
    );
    // Not reported again while it stays so; readable again (unchanged), nothing to send.
    assert!(
        t.scan(listing(&[("deploy.md", Seen::Unreadable)]))
            .is_empty()
    );
    assert!(t.scan(listing(&[])).is_empty());
}
