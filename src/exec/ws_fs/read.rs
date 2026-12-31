//! The runner's reads from a run's `ws/` (#65): the agent workspace's `.claude/CLAUDE.md` (to keep
//! its other text) and the listing of its memory directory. Like the writes, every path goes
//! through [`walk`] (a link out of `ws/` is an error), and a file is opened with `O_NOFOLLOW`
//! from its directory's descriptor and read only once `fstat` says it is a regular file — so a
//! memory the agent made a symlink (to the operator's Claude login, say) is never read.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;

use rustix::fs::{FileType, Mode, OFlags};
use rustix::io::Errno;

use super::WsRoot;
use super::walk::{Last, kind_at, walk};
use crate::agent::memory::sync::Seen;

/// The first `max` bytes of the regular file `name` in `dir` and its size; `None` when it is not
/// a regular file (anymore).
fn read_at(dir: &OwnedFd, name: &OsStr, max: u64) -> Result<Option<(Vec<u8>, u64)>, Errno> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = match rustix::fs::openat(dir, name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP) => return Ok(None),
        Err(e) => return Err(e),
    };
    let st = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Ok(None);
    }
    let mut data = Vec::new();
    std::fs::File::from(fd)
        .take(max)
        .read_to_end(&mut data)
        .map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::IO))?;
    Ok(Some((data, st.st_size.max(0) as u64)))
}

/// The first `max` bytes of the regular file `root/<rel>` and its size (`None`: it does not
/// exist). A directory, a FIFO or a link swapped in there is an error.
pub(in crate::exec) fn read_file(
    root: &WsRoot,
    rel: &str,
    max: u64,
) -> Result<Option<(Vec<u8>, u64)>, String> {
    let Some((w, Some(file))) = walk(root, rel, Last::File, false)? else {
        return Ok(None);
    };
    let shown = w.rel().join(&file);
    let shown = shown.display();
    match kind_at(w.dir(), &file).map_err(|e| format!("reading {shown}: {e}"))? {
        None => Ok(None),
        Some(FileType::RegularFile) => match read_at(w.dir(), &file, max) {
            Ok(Some(read)) => Ok(Some(read)),
            Ok(None) => Err(format!("{shown} is not a regular file")),
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(format!("reading {shown}: {e}")),
        },
        Some(_) => Err(format!("{shown} is not a regular file")),
    }
}

/// The directory `root/<rel>` as a listing (`None`: it does not exist): each regular file's first
/// `max` bytes, anything else that is no directory as [`Seen::Other`] (never read). Directories
/// and names that are not UTF-8 are left out. An entry its permissions keep from the runner is
/// [`Seen::Unreadable`] — the tracker refuses it (never a delete), the rest still syncs; any
/// other error (transient: the next scan retries) fails the listing.
pub(in crate::exec) fn scan_dir(
    root: &WsRoot,
    rel: &str,
    max: u64,
) -> Result<Option<BTreeMap<String, Seen>>, String> {
    let Some((w, _)) = walk(root, rel, Last::Dir, false)? else {
        return Ok(None);
    };
    let io = |e: Errno| format!("listing {}: {e}", w.rel().display());
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(w.dir()).map_err(io)? {
        let entry = entry.map_err(io)?;
        let n = entry.file_name().to_bytes();
        if n != b"." && n != b".." {
            names.push(n.to_vec());
        }
    }
    let mut out = BTreeMap::new();
    for raw in names {
        let Ok(name) = String::from_utf8(raw) else {
            continue;
        };
        let os = OsStr::from_bytes(name.as_bytes());
        let seen = match kind_at(w.dir(), os) {
            Ok(None) | Ok(Some(FileType::Directory)) => continue,
            Ok(Some(FileType::RegularFile)) => match read_at(w.dir(), os, max) {
                Ok(Some((data, size))) => Seen::File { data, size },
                Ok(None) => Seen::Other,
                Err(Errno::NOENT) => continue,
                Err(Errno::ACCESS | Errno::PERM) => Seen::Unreadable,
                Err(e) => return Err(io(e)),
            },
            Ok(Some(_)) => Seen::Other,
            // `statat` needs only search rights on the directory, which the listing has.
            Err(e) => return Err(format!("listing {}: {e}", w.rel().display())),
        };
        out.insert(name, seen);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::exec::workspace::TestDir;

    #[test]
    fn a_listing_reads_regular_files_only_and_never_follows_a_link() {
        let dir = TestDir::new("sy-wsread");
        let ws = dir.0.join("ws");
        let mem = ws.join(".claude/memory");
        std::fs::create_dir_all(&mem).unwrap();
        std::fs::create_dir_all(dir.0.join("outside")).unwrap();
        let secret = dir.0.join("outside/credentials.json");
        std::fs::write(&secret, "operator-login").unwrap();
        std::fs::write(mem.join("a.md"), "# A\nbody").unwrap();
        std::fs::write(mem.join("big.md"), "0123456789").unwrap();
        symlink(&secret, mem.join("creds.md")).unwrap();
        symlink("a.md", mem.join("inside.md")).unwrap();
        std::fs::create_dir(mem.join("sub")).unwrap();
        let root = WsRoot {
            path: ws.clone(),
            real: None,
        };
        let l = scan_dir(&root, ".claude/memory", 4).unwrap().unwrap();
        let names: Vec<&str> = l.keys().map(String::as_str).collect();
        assert_eq!(names, ["a.md", "big.md", "creds.md", "inside.md"]);
        assert_eq!(
            l["big.md"],
            Seen::File {
                data: b"0123".to_vec(),
                size: 10
            }
        );
        assert_eq!(l["creds.md"], Seen::Other, "a link is never read");
        assert_eq!(l["inside.md"], Seen::Other);
        assert!(scan_dir(&root, ".claude/none", 4).unwrap().is_none());
        // The directory itself a link out of the workspace: refused.
        std::fs::remove_dir_all(&mem).unwrap();
        symlink(dir.0.join("outside"), &mem).unwrap();
        let e = scan_dir(&root, ".claude/memory", 4).unwrap_err();
        assert!(e.contains("symlink pointing outside"), "{e}");
    }

    #[test]
    fn an_unreadable_file_is_listed_as_such_and_the_rest_still_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("sy-wsread");
        let ws = dir.0.join("ws");
        let mem = ws.join(".claude/memory");
        std::fs::create_dir_all(&mem).unwrap();
        std::fs::write(mem.join("a.md"), "# A\n").unwrap();
        std::fs::write(mem.join("locked.md"), "# L\n").unwrap();
        std::fs::set_permissions(
            mem.join("locked.md"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
        let root = WsRoot {
            path: ws.clone(),
            real: None,
        };
        let l = scan_dir(&root, ".claude/memory", 10).unwrap().unwrap();
        assert_eq!(
            l["a.md"],
            Seen::File {
                data: b"# A\n".to_vec(),
                size: 4
            }
        );
        // Root reads anything: there the file is simply read.
        if std::fs::read(mem.join("locked.md")).is_err() {
            assert_eq!(l["locked.md"], Seen::Unreadable);
        }
    }

    #[test]
    fn a_file_is_read_without_following_its_last_link_out() {
        let dir = TestDir::new("sy-wsread");
        let ws = dir.0.join("ws");
        std::fs::create_dir_all(ws.join(".claude")).unwrap();
        let root = WsRoot {
            path: ws.clone(),
            real: None,
        };
        assert!(read_file(&root, ".claude/CLAUDE.md", 10).unwrap().is_none());
        std::fs::write(ws.join(".claude/CLAUDE.md"), "# Repo\n").unwrap();
        assert_eq!(
            read_file(&root, ".claude/CLAUDE.md", 3).unwrap(),
            Some((b"# R".to_vec(), 7))
        );
        std::fs::remove_file(ws.join(".claude/CLAUDE.md")).unwrap();
        std::fs::write(dir.0.join("secret"), "x").unwrap();
        symlink(dir.0.join("secret"), ws.join(".claude/CLAUDE.md")).unwrap();
        assert!(read_file(&root, ".claude/CLAUDE.md", 10).is_err());
        std::fs::remove_file(ws.join(".claude/CLAUDE.md")).unwrap();
        std::fs::create_dir(ws.join(".claude/CLAUDE.md")).unwrap();
        assert!(read_file(&root, ".claude/CLAUDE.md", 10).is_err());
    }
}
