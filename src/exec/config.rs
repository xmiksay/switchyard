//! The settings of the local executor (roadmap Fáze 4; since Fáze 6 the runner daemon's):
//! `SY_RUNNER_CAPACITY`, `SY_RUNNER_WORKDIR`, `SY_RUNNER_MEMORY_BYTES`,
//! `SY_RUNNER_MAX_FILE_BYTES`, `SY_RUNNER_GIT` and `SY_RUNNER_AGENT_MEMORY_BYTES` (Fáze 7), and
//! the two ceilings the server applies too,
//! `SY_COMMAND_MAX_DURATION` and `SY_COMMAND_MAX_OUTPUT_BYTES`.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};

#[derive(Debug, Clone)]
pub struct CommandConfig {
    /// `SY_RUNNER_CAPACITY` (default 2): processes at once (a runner's leases).
    pub max_concurrent: usize,
    /// `SY_RUNNER_WORKDIR` (default `/tmp/sy-runner`): each run's working directory is
    /// `{workdir}/{run_id}`, removed after the run; at startup every run-id-named entry goes.
    pub workdir: PathBuf,
    /// `SY_COMMAND_MAX_DURATION` (seconds, default 3600): no command runs longer, whatever its
    /// own `max_duration`.
    pub max_duration: Duration,
    /// `SY_COMMAND_MAX_OUTPUT_BYTES` (default 1 MiB): no stream keeps more, whatever the
    /// command's own `max_output_bytes`.
    pub max_output_bytes: usize,
    /// `SY_RUNNER_MEMORY_BYTES` (default 2 GiB, `0` = none): `RLIMIT_AS` of the process.
    pub memory_bytes: u64,
    /// `SY_RUNNER_MAX_FILE_BYTES` (default 256 MiB): `RLIMIT_FSIZE`.
    pub max_file_bytes: u64,
    /// `SY_RUNNER_AGENT_MEMORY_BYTES` (default 0 = none): `RLIMIT_AS` of an agent's CLI — Node/V8
    /// reserves far more address space than it uses, so `SY_RUNNER_MEMORY_BYTES` would kill it.
    pub agent_memory_bytes: u64,
    /// `SY_RUNNER_GIT` (absolute, default `/usr/bin/git`): the `git` of `checkout` steps.
    pub git: PathBuf,
    /// Between SIGTERM and SIGKILL of a process group.
    pub grace: Duration,
    /// The binary whose hidden `__exec` subcommand sets the limits and execs the program — this
    /// executable unless set (tests point it at the built `switchyard`).
    pub shim: Option<PathBuf>,
}

impl Default for CommandConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 2,
            workdir: PathBuf::from("/tmp/sy-runner"),
            max_duration: Duration::from_secs(3600),
            max_output_bytes: 1024 * 1024,
            memory_bytes: 2 * 1024 * 1024 * 1024,
            max_file_bytes: 256 * 1024 * 1024,
            agent_memory_bytes: 0,
            git: PathBuf::from("/usr/bin/git"),
            grace: Duration::from_secs(5),
            shim: None,
        }
    }
}

impl CommandConfig {
    pub fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<Self> {
        let d = Self::default();
        let num = |key: &str, default: u64| -> Result<u64> {
            match get(key) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse()
                    .map_err(|e| anyhow::anyhow!("{key} must be a number: {e}")),
            }
        };
        let max_concurrent = num("SY_RUNNER_CAPACITY", d.max_concurrent as u64)?;
        if !(1..=64).contains(&max_concurrent) {
            bail!("SY_RUNNER_CAPACITY must be between 1 and 64");
        }
        let max_duration = num("SY_COMMAND_MAX_DURATION", d.max_duration.as_secs())?;
        if max_duration == 0 {
            bail!("SY_COMMAND_MAX_DURATION must be at least 1 second");
        }
        let workdir = get("SY_RUNNER_WORKDIR")
            .map(PathBuf::from)
            .unwrap_or(d.workdir);
        if !workdir.is_absolute() {
            bail!("SY_RUNNER_WORKDIR must be an absolute path");
        }
        if workdir.parent().is_none() {
            bail!("SY_RUNNER_WORKDIR must not be the root directory");
        }
        Ok(Self {
            max_concurrent: max_concurrent as usize,
            workdir,
            max_duration: Duration::from_secs(max_duration),
            max_output_bytes: num("SY_COMMAND_MAX_OUTPUT_BYTES", d.max_output_bytes as u64)?
                as usize,
            memory_bytes: num("SY_RUNNER_MEMORY_BYTES", d.memory_bytes)?,
            max_file_bytes: num("SY_RUNNER_MAX_FILE_BYTES", d.max_file_bytes)?,
            agent_memory_bytes: num("SY_RUNNER_AGENT_MEMORY_BYTES", d.agent_memory_bytes)?,
            git: match get("SY_RUNNER_GIT") {
                Some(p) => super::process::absolute(&p, "SY_RUNNER_GIT")?,
                None => d.git,
            },
            grace: d.grace,
            shim: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)]) -> Result<CommandConfig> {
        let map: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        CommandConfig::from_lookup(&|k| map.get(k).cloned())
    }

    #[test]
    fn defaults_and_overrides() {
        let c = parse(&[]).unwrap();
        assert_eq!(c.max_concurrent, 2);
        assert_eq!(c.workdir, PathBuf::from("/tmp/sy-runner"));
        let c = parse(&[
            ("SY_RUNNER_CAPACITY", "1"),
            ("SY_RUNNER_WORKDIR", "/var/sy"),
        ])
        .unwrap();
        assert_eq!(c.max_concurrent, 1);
        assert_eq!(c.workdir, PathBuf::from("/var/sy"));
    }

    #[test]
    fn nonsense_is_refused() {
        assert!(parse(&[("SY_RUNNER_CAPACITY", "0")]).is_err());
        assert!(parse(&[("SY_RUNNER_CAPACITY", "65")]).is_err());
        assert!(parse(&[("SY_COMMAND_MAX_DURATION", "0")]).is_err());
        assert!(parse(&[("SY_RUNNER_WORKDIR", "relative")]).is_err());
        assert!(parse(&[("SY_RUNNER_WORKDIR", "/")]).is_err());
        assert!(parse(&[("SY_RUNNER_MEMORY_BYTES", "lots")]).is_err());
        assert!(parse(&[("SY_RUNNER_GIT", "git")]).is_err());
    }
}
