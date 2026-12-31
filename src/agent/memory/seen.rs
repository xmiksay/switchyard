//! A memory directory entry as the runner lists it, and its fingerprint (issue #65) — the input of
//! [`super::sync::Tracker`], which keeps no memory text of its own.

use sha2::{Digest, Sha256};

/// A file's content fingerprint (sha256), so the tracker keeps no memory text of its own.
pub type Sig = [u8; 32];

/// One directory entry as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// A regular file: its first [`super::sync::Tracker::read_limit`] bytes (`data`) and its size.
    File { data: Vec<u8>, size: u64 },
    /// A symlink, a FIFO, … — never read.
    Other,
    /// A regular file the runner could not read (its permissions): refused, never a delete.
    Unreadable,
}

impl Seen {
    pub fn sig(&self) -> Sig {
        match self {
            Self::File { data, size } => {
                let mut h = Sha256::new();
                h.update(data);
                if *size > data.len() as u64 {
                    h.update(size.to_le_bytes());
                }
                h.finalize().into()
            }
            Self::Other => [0xff; 32],
            Self::Unreadable => [0xfe; 32],
        }
    }
}

/// The fingerprint of a text as a file holding it lists.
pub fn sig(text: &str) -> Sig {
    Sha256::digest(text.as_bytes()).into()
}
