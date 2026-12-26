//! `switchyard-runner install <dir>` (roadmap Fáze 9): copies the running binary into `dir` as
//! `switchyard-runner`, mode 0755. A k8s Job's init container (the static runner image) runs it
//! into an emptyDir the job's own image then runs the binary from. Written to a temporary name
//! and renamed, so a half-copied binary is never executable under the real one.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The binary's name in `dir`.
pub const BINARY: &str = "switchyard-runner";

/// Copies this process's own executable into `dir`.
pub fn install(dir: &Path) -> Result<PathBuf> {
    let me = std::env::current_exe().context("finding this binary")?;
    install_from(&me, dir)
}

/// Copies `src` into `dir` as [`BINARY`], mode 0755.
pub fn install_from(src: &Path, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let target = dir.join(BINARY);
    let tmp = dir.join(format!(".{BINARY}.tmp"));
    std::fs::copy(src, &tmp)
        .with_context(|| format!("copying {} to {}", src.display(), tmp.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
        .with_context(|| format!("making {} executable", tmp.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("installing {}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binary_is_copied_executable() {
        let base = std::env::temp_dir().join(format!("sy-install-{}", uuid::Uuid::new_v4()));
        let src = base.join("src-bin");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(&src, b"#!/bin/sh\n").unwrap();
        let dir = base.join("sy").join("bin");
        let got = install_from(&src, &dir).unwrap();
        assert_eq!(got, dir.join(BINARY));
        assert_eq!(std::fs::read(&got).unwrap(), b"#!/bin/sh\n");
        let mode = std::fs::metadata(&got).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        // Installing again replaces it.
        std::fs::write(&src, b"v2").unwrap();
        install_from(&src, &dir).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"v2");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_missing_source_is_an_error() {
        let base = std::env::temp_dir().join(format!("sy-install-{}", uuid::Uuid::new_v4()));
        assert!(install_from(&base.join("nope"), &base.join("bin")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
