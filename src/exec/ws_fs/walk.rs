//! The one "stays in the workspace" check: a path below `ws/` resolved component by component
//! from the `ws/` descriptor, every symlink read (`readlinkat`) and its target walked the same
//! way — never handed to the kernel to follow.
//!
//! A link whose target stays inside `ws/` (relative, or absolute under `ws/`'s own path) is used
//! as it is; one that leads out of it — `..` above `ws/`, or an absolute target elsewhere — ends
//! the walk with an error naming the link. Each directory is entered with
//! `openat(O_DIRECTORY | O_NOFOLLOW)` from the one before it, so a link swapped in between the
//! check and the open fails that open instead of being followed. No link is ever changed.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::WsRoot;

/// As Linux's `MAXSYMLINKS`: a loop of links ends here.
const MAX_LINKS: usize = 40;
const DIR_MODE: u32 = 0o700;

pub(super) fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

/// What sits at `name` in `dir`, not following a symlink (`None`: nothing).
pub(super) fn kind_at(dir: &OwnedFd, name: &OsStr) -> std::io::Result<Option<FileType>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => Ok(Some(FileType::from_raw_mode(st.st_mode))),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The names of `rel`'s components: relative, `.` skipped, nothing that climbs out.
pub(super) fn names(rel: &str) -> Result<VecDeque<OsString>, String> {
    let mut out = VecDeque::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) => out.push_back(n.to_owned()),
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

fn outside(link: &Path) -> String {
    format!(
        "workspace path {} is a symlink pointing outside the workspace",
        link.display()
    )
}

/// A link's target as components to walk next; `true`: from `ws/` itself (an absolute target
/// under either of its paths, [`WsRoot`]). An empty target is an error, never `.`.
fn target_parts(
    target: &Path,
    root: &WsRoot,
    link: &Path,
) -> Result<(bool, Vec<OsString>), String> {
    if target.as_os_str().is_empty() {
        return Err(format!(
            "workspace path {} is a symlink with an empty target",
            link.display()
        ));
    }
    let (from_root, rest) = if target.is_absolute() {
        let rest = [Some(root.path.as_path()), root.real.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|r| target.strip_prefix(r).ok())
            .ok_or_else(|| outside(link))?;
        (true, rest)
    } else {
        (false, target)
    };
    let mut parts = Vec::new();
    for c in rest.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_owned()),
            Component::ParentDir => parts.push(OsString::from("..")),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return Err(outside(link)),
        }
    }
    Ok((from_root, parts))
}

/// Where a walk stands: `ws/` and the real directories entered below it.
pub(super) struct Walk {
    root: OwnedFd,
    stack: Vec<(OwnedFd, OsString)>,
}

impl Walk {
    /// The directory the walk stands in.
    pub(super) fn dir(&self) -> &OwnedFd {
        self.stack.last().map_or(&self.root, |(fd, _)| fd)
    }

    /// The real path of that directory relative to `ws/` (no symlink in it).
    pub(super) fn rel(&self) -> PathBuf {
        self.stack.iter().map(|(_, n)| n.as_os_str()).collect()
    }

    fn enter(
        &mut self,
        name: OsString,
        kind: Option<FileType>,
        create: bool,
    ) -> Result<bool, String> {
        let shown = self.rel().join(&name);
        let io = |what: &str, e: Errno| format!("{what} {}: {e}", shown.display());
        match kind {
            Some(FileType::Directory) => {}
            None if create => {
                rustix::fs::mkdirat(self.dir(), name.as_os_str(), Mode::from_raw_mode(DIR_MODE))
                    .map_err(|e| io("creating", e))?
            }
            None => return Ok(false),
            Some(_) => return Err(format!("{} is not a directory", shown.display())),
        }
        let fd = rustix::fs::openat(self.dir(), name.as_os_str(), dir_flags(), Mode::empty())
            .map_err(|e| io("opening", e))?;
        self.stack.push((fd, name));
        Ok(true)
    }
}

/// How the last component is taken.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Last {
    /// A directory like the others.
    Dir,
    /// A file's name, returned unopened (a link there still resolved).
    File,
}

/// Resolves `root/<rel>` inside `root` (see the module doc). Every directory on the way must be
/// a real one once links are resolved; `create` makes the missing ones, else a missing one
/// answers `Ok(None)`. With [`Last::File`] the last name comes back beside the walk.
pub(super) fn walk(
    root: &WsRoot,
    rel: &str,
    last: Last,
    create: bool,
) -> Result<Option<(Walk, Option<OsString>)>, String> {
    let mut todo = names(rel)?;
    if last == Last::File && todo.is_empty() {
        return Err(format!("path {rel:?} names no file"));
    }
    let root_fd = rustix::fs::openat(CWD, &root.path, dir_flags(), Mode::empty())
        .map_err(|e| format!("opening the workspace: {e}"))?;
    let mut w = Walk {
        root: root_fd,
        stack: Vec::new(),
    };
    let mut links = 0;
    // The link whose target is being walked: what a `..` above `ws/` came through.
    let mut via = PathBuf::new();
    while let Some(name) = todo.pop_front() {
        if name == ".." {
            if w.stack.pop().is_none() {
                return Err(outside(&via));
            }
            continue;
        }
        let shown = w.rel().join(&name);
        let kind = kind_at(w.dir(), name.as_os_str())
            .map_err(|e| format!("reading {}: {e}", shown.display()))?;
        if kind == Some(FileType::Symlink) {
            links += 1;
            if links > MAX_LINKS {
                return Err(format!("{}: too many levels of symlinks", shown.display()));
            }
            let target = rustix::fs::readlinkat(w.dir(), name.as_os_str(), Vec::new())
                .map_err(|e| format!("reading the symlink {}: {e}", shown.display()))?;
            let target = PathBuf::from(OsString::from_vec(target.into_bytes()));
            let (from_root, parts) = target_parts(&target, root, &shown)?;
            if from_root {
                w.stack.clear();
            }
            for p in parts.into_iter().rev() {
                todo.push_front(p);
            }
            via = shown;
            continue;
        }
        if last == Last::File && todo.is_empty() {
            return Ok(Some((w, Some(name))));
        }
        if !w.enter(name, kind, create)? {
            return Ok(None);
        }
    }
    if last == Last::File {
        return Err(format!("path {rel:?} resolves to a directory"));
    }
    Ok(Some((w, None)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absolute_target_under_either_root_path_and_an_empty_one() {
        let root = WsRoot {
            path: PathBuf::from("/link/ws"),
            real: Some(PathBuf::from("/real/ws")),
        };
        let link = Path::new("l");
        for t in ["/link/ws/a/b", "/real/ws/a/b"] {
            let (from_root, parts) = target_parts(Path::new(t), &root, link).unwrap();
            assert!(from_root, "{t}");
            assert_eq!(parts, ["a", "b"], "{t}");
        }
        assert!(target_parts(Path::new("/other/ws/a"), &root, link).is_err());
        let e = target_parts(Path::new(""), &root, link).unwrap_err();
        assert!(e.contains("empty target"), "{e}");
    }
}
