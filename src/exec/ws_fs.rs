//! The runner's own writes into a run's `ws/` (#60) — the agent's job files, `.mcp.json`, a
//! checkout's target, a setup step's `cwd` and the removal of planted settings files — which
//! never leave it, whatever a setup step, a repo checked out at `.` or an earlier run of a
//! session planted there.
//!
//! Every path goes through [`walk::walk`], the one "stays in the workspace" check: a symlink
//! whose target stays in `ws/` (`.claude -> config/claude`, `.claude/skills -> ../skills`) is
//! used as it is, one that leads out of it fails the run (`setup_failed`, naming the link) before
//! anything is written. The runner never changes a symlink — it neither replaces one with a
//! directory nor deletes it — with one exception: a settings file that is itself a link is
//! unlinked ([`remove_entries`]), its target untouched. Only these predefined paths are checked;
//! nothing else in the checkout is scanned.
//!
//! A job file is created with `O_CREAT | O_EXCL | O_NOFOLLOW` in its (real) directory; a regular
//! file already there is unlinked first, so a hard link to something outside is never written
//! through. A directory where the file goes, or a file where a directory goes, is an error.
//! Reads (#65: `.claude/CLAUDE.md`, the memory directory) are `O_NOFOLLOW` too (`read`).

mod read;
mod walk;

use std::ffi::{CString, OsStr};
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

pub(super) use read::{read_file, scan_dir};
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use walk::{Last, dir_flags, kind_at, walk};

const FILE_MODE: u32 = 0o600;

/// A run's `ws/`: its path and, beside it, the same path under the runner's work directory
/// canonicalized once when the workspace was made — from the runner's own configuration, never
/// from what is in the workspace. An absolute link may name `ws/` by either: under a symlinked
/// work directory a process's `getcwd` gives the canonical one.
pub(super) struct WsRoot {
    pub(super) path: PathBuf,
    pub(super) real: Option<PathBuf>,
}

/// `root/<rel>` as a real directory, made where missing (`rel` empty: `root`); its path with
/// every link resolved. A process gets that plain path, so what holds for it is this check
/// only: nothing else runs in `ws/` while the runner prepares the next step.
pub(super) fn create_dirs(root: &WsRoot, rel: &str) -> Result<PathBuf, String> {
    match walk(root, rel, Last::Dir, true)? {
        Some((w, _)) => Ok(root.path.join(w.rel())),
        None => Err(format!("creating {rel:?} in the workspace failed")),
    }
}

/// The existing directory `root/<rel>`, its path with every link resolved (see [`create_dirs`]).
pub(super) fn existing_dir(root: &WsRoot, rel: &str) -> Result<PathBuf, String> {
    match walk(root, rel, Last::Dir, false)? {
        Some((w, _)) => Ok(root.path.join(w.rel())),
        None => Err(format!("{rel:?} does not exist in the workspace")),
    }
}

/// Writes `text` to `root/<rel>` as a new file, its directories created (see the module doc).
pub(super) fn write_file(root: &WsRoot, rel: &str, text: &[u8]) -> Result<(), String> {
    let Some((w, Some(file))) = walk(root, rel, Last::File, true)? else {
        return Err(format!("path {rel:?} names no file"));
    };
    let dir = w.dir();
    let shown = w.rel().join(&file);
    let shown = shown.display();
    match kind_at(dir, &file).map_err(|e| format!("reading {shown}: {e}"))? {
        None => {}
        Some(FileType::Directory) => return Err(format!("{shown} is a directory")),
        // Swapped in since the walk resolved it: never followed, never removed.
        Some(FileType::Symlink) => return Err(format!("{shown} turned into a symlink")),
        Some(_) => rustix::fs::unlinkat(dir, &file, AtFlags::empty())
            .map_err(|e| format!("removing {shown}: {e}"))?,
    }
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(dir, &file, flags, Mode::from_raw_mode(FILE_MODE))
        .map_err(|e| format!("creating {shown}: {e}"))?;
    std::fs::File::from(fd)
        .write_all(text)
        .map_err(|e| format!("writing {shown}: {e}"))
}

/// Removes each of `names` from the directory `root/<dir>` (nothing: done). A link there is
/// unlinked itself, a directory removed with its contents — neither followed.
pub(super) fn remove_entries(root: &WsRoot, dir: &str, names: &[&str]) -> Result<(), String> {
    let Some((w, _)) = walk(root, dir, Last::Dir, false)? else {
        return Ok(());
    };
    for name in names {
        let shown = w.rel().join(name);
        let name = OsStr::new(name);
        let removed = match kind_at(w.dir(), name) {
            Ok(None) => Ok(()),
            Ok(Some(FileType::Directory)) => remove_tree(w.dir(), name),
            Ok(Some(_)) => {
                rustix::fs::unlinkat(w.dir(), name, AtFlags::empty()).map_err(Into::into)
            }
            Err(e) => Err(e),
        };
        removed.map_err(|e| format!("removing {} from the workspace: {e}", shown.display()))?;
    }
    Ok(())
}

/// Removes the directory `name` in `parent` and everything in it, through descriptors only.
fn remove_tree(parent: &OwnedFd, name: &OsStr) -> std::io::Result<()> {
    let fd = rustix::fs::openat(parent, name, dir_flags(), Mode::empty())?;
    let mut entries: Vec<CString> = Vec::new();
    for entry in rustix::fs::Dir::read_from(&fd)? {
        let entry = entry?;
        let n = entry.file_name();
        if n.to_bytes() != b"." && n.to_bytes() != b".." {
            entries.push(n.to_owned());
        }
    }
    for n in entries {
        let n = OsStr::from_bytes(n.to_bytes());
        match kind_at(&fd, n)? {
            Some(FileType::Directory) => remove_tree(&fd, n)?,
            Some(_) => rustix::fs::unlinkat(&fd, n, AtFlags::empty())?,
            None => {}
        }
    }
    rustix::fs::unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(Into::into)
}

#[cfg(test)]
mod tests;
