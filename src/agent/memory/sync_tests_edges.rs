//! `sync.rs`'s edge cases (issue #65): a stored file larger than `max_bytes`, a delete of
//! nothing.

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
