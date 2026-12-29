//! Writes into a run's `ws/` that never leave it (#60), whatever a setup step, a repo checked out
//! at `.` or an earlier run of a session planted there.
//!
//! Every directory a path passes through is opened with `openat(O_DIRECTORY | O_NOFOLLOW)` from
//! the fd of the one before it, starting at `ws/` itself, and the file is created with
//! `O_CREAT | O_EXCL | O_NOFOLLOW` in the last one — so no symlink is ever followed, not even one
//! swapped in between the check and the open (that open fails instead). A directory component
//! that is a symlink is **replaced**, as `agent::runtime::claude_ws` replaces a symlinked
//! `.claude` (#49): the link itself is unlinked (its target untouched) and a real `0700`
//! directory created in its place, with a warning. Replacing, not refusing, because a repo may
//! well link `.claude/skills/<x>` to a shared directory: the job's own files then win over the
//! repo's, which is what an approved definition means. A planted file or symlink where a job file
//! goes is unlinked and the file created anew; anything else in the way (a regular file as a
//! directory component, a directory as the file) is an error.

use std::ffi::OsStr;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::path::{Component, Path};

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags};
use rustix::io::Errno;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

/// The names of `rel`'s components: relative, `.` skipped, nothing that climbs out.
fn names(rel: &str) -> Result<Vec<&OsStr>, String> {
    let mut out = Vec::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "path {rel:?} must be relative and stay in the workspace"
                ));
            }
        }
    }
    Ok(out)
}

/// What sits at `name` in `dir`, not following a symlink (`None`: nothing).
fn kind_at(dir: &OwnedFd, name: &OsStr) -> std::io::Result<Option<FileType>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => Ok(Some(FileType::from_raw_mode(st.st_mode))),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Opens the real directory `name` in `parent`, creating it — or replacing a symlink there.
fn subdir(parent: &OwnedFd, name: &OsStr, shown: &Path) -> Result<OwnedFd, String> {
    let io = |what: &str, e: std::io::Error| format!("{what} {}: {e}", shown.display());
    match kind_at(parent, name).map_err(|e| io("reading", e))? {
        Some(FileType::Directory) => {}
        Some(FileType::Symlink) => {
            tracing::warn!(
                path = %shown.display(),
                "runner: a workspace directory is a symlink, replaced by a directory"
            );
            rustix::fs::unlinkat(parent, name, AtFlags::empty())
                .map_err(|e| io("removing the symlink", e.into()))?;
            rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(DIR_MODE))
                .map_err(|e| io("creating", e.into()))?;
        }
        Some(_) => return Err(format!("{} is not a directory", shown.display())),
        None => rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(DIR_MODE))
            .map_err(|e| io("creating", e.into()))?,
    }
    rustix::fs::openat(parent, name, dir_flags(), Mode::empty())
        .map_err(|e| io("opening", e.into()))
}

/// Opens `root` (the run's `ws/`, which the runner created) and then each of `dirs` below it.
fn open_dirs(root: &Path, dirs: &[&OsStr]) -> Result<OwnedFd, String> {
    let mut fd = rustix::fs::openat(CWD, root, dir_flags(), Mode::empty())
        .map_err(|e| format!("opening the workspace: {e}"))?;
    let mut shown = std::path::PathBuf::new();
    for name in dirs {
        shown.push(name);
        fd = subdir(&fd, name, &shown)?;
    }
    Ok(fd)
}

/// Makes `root/<rel>` and every directory on the way real directories (`rel` empty: `root`).
pub(super) fn create_dirs(root: &Path, rel: &str) -> Result<(), String> {
    open_dirs(root, &names(rel)?).map(drop)
}

/// Writes `text` to `root/<rel>` as a new file, its directories created (see the module doc).
pub(super) fn write_file(root: &Path, rel: &str, text: &[u8]) -> Result<(), String> {
    let names = names(rel)?;
    let Some((&file, dirs)) = names.split_last() else {
        return Err(format!("path {rel:?} names no file"));
    };
    let dir = open_dirs(root, dirs)?;
    match kind_at(&dir, file).map_err(|e| format!("reading {rel:?}: {e}"))? {
        None => {}
        Some(FileType::Directory) => return Err(format!("{rel:?} is a directory")),
        Some(kind) => {
            if kind == FileType::Symlink {
                tracing::warn!(path = %rel, "runner: a workspace file is a symlink, replaced");
            }
            rustix::fs::unlinkat(&dir, file, AtFlags::empty())
                .map_err(|e| format!("removing {rel:?}: {e}"))?;
        }
    }
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(&dir, file, flags, Mode::from_raw_mode(FILE_MODE))
        .map_err(|e| format!("creating {rel:?}: {e}"))?;
    std::fs::File::from(fd)
        .write_all(text)
        .map_err(|e| format!("writing {rel:?}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::workspace::TestDir;
    use std::os::unix::fs::symlink;

    fn is_real_dir(p: &Path) -> bool {
        std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
    }

    /// `ws/` beside an `outside/` holding `keep`.
    fn setup() -> (TestDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = TestDir::new("sy-wsfs");
        let ws = dir.0.join("ws");
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "keep").unwrap();
        (dir, ws, outside)
    }

    fn untouched(outside: &Path) {
        let names: Vec<_> = std::fs::read_dir(outside)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["keep"], "something was written outside");
        assert_eq!(
            std::fs::read_to_string(outside.join("keep")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn files_and_directories_are_created_and_rewritten() {
        let (_d, ws, _) = setup();
        write_file(&ws, "./.claude/agents/r.md", b"one").unwrap();
        write_file(&ws, ".claude/agents/r.md", b"two").unwrap();
        assert_eq!(
            std::fs::read_to_string(ws.join(".claude/agents/r.md")).unwrap(),
            "two"
        );
        create_dirs(&ws, "a/b").unwrap();
        create_dirs(&ws, ".").unwrap();
        assert!(is_real_dir(&ws.join("a/b")));
        for bad in ["../x", "/etc/x", "a/../../x", "", "."] {
            assert!(write_file(&ws, bad, b"x").is_err(), "{bad}");
        }
        assert!(create_dirs(&ws, "../x").is_err());
    }

    #[test]
    fn symlinked_directories_are_replaced_not_followed() {
        let (_d, ws, outside) = setup();
        std::fs::create_dir_all(ws.join(".claude/skills")).unwrap();
        symlink(&outside, ws.join(".claude/agents")).unwrap();
        symlink("../../../outside", ws.join(".claude/skills/x")).unwrap();
        write_file(&ws, ".claude/agents/r.md", b"r").unwrap();
        write_file(&ws, ".claude/skills/x/SKILL.md", b"s").unwrap();
        untouched(&outside);
        for d in [".claude/agents", ".claude/skills/x"] {
            assert!(is_real_dir(&ws.join(d)), "{d}");
        }
        assert!(ws.join(".claude/skills/x/SKILL.md").is_file());
        // A symlinked `.claude` itself, and a directory made for a checkout.
        std::fs::remove_dir_all(ws.join(".claude")).unwrap();
        symlink(&outside, ws.join(".claude")).unwrap();
        symlink(&outside, ws.join("repo")).unwrap();
        write_file(&ws, ".claude/agents/r.md", b"r").unwrap();
        create_dirs(&ws, "repo/sub").unwrap();
        untouched(&outside);
        assert!(is_real_dir(&ws.join(".claude")) && is_real_dir(&ws.join("repo/sub")));
    }

    #[test]
    fn a_planted_file_link_is_replaced_and_its_target_kept() {
        let (_d, ws, outside) = setup();
        symlink(outside.join("keep"), ws.join(".mcp.json")).unwrap();
        // A dangling one, which `O_CREAT` without `O_EXCL` would create outside.
        symlink(outside.join("new"), ws.join("dangling")).unwrap();
        write_file(&ws, ".mcp.json", b"{}").unwrap();
        write_file(&ws, "dangling", b"x").unwrap();
        untouched(&outside);
        for f in [".mcp.json", "dangling"] {
            let m = std::fs::symlink_metadata(ws.join(f)).unwrap();
            assert!(m.is_file(), "{f}");
        }
        assert_eq!(std::fs::read_to_string(ws.join(".mcp.json")).unwrap(), "{}");
    }

    #[test]
    fn what_cannot_be_replaced_is_refused() {
        let (_d, ws, _) = setup();
        std::fs::write(ws.join("f"), "x").unwrap();
        assert!(
            write_file(&ws, "f/x", b"x").is_err(),
            "a file as a directory"
        );
        std::fs::create_dir_all(ws.join("d/sub")).unwrap();
        assert!(
            write_file(&ws, "d", b"x").is_err(),
            "a directory as the file"
        );
        assert!(ws.join("d/sub").is_dir());
    }
}
