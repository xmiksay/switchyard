//! The setup half of [`LocalExecutor`] (split from `local.rs`, Fáze 7): one setup step as a
//! process (argv, environment, working directory, time limit, extra secrets), and the helpers
//! that fold each process's output into the job's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::process::Ran;
use super::reader::Tap;
use super::shim::Limits;
use super::{ExecOutcome, Finished, Job, LocalExecutor, Stream, Workspace, checkout};
use crate::command::Captured;
use crate::runner::protocol::{SetupReport, SetupStep};

impl LocalExecutor {
    pub(super) fn limits(&self, max: Duration, address_space: u64) -> Limits {
        Limits {
            nofile: 1024,
            fsize: self.cfg.max_file_bytes,
            address_space,
            // A backstop under the wall clock, which is what normally ends a busy process.
            cpu_seconds: max.as_secs() + 5,
        }
    }

    pub(super) fn tap(job: &Job, stream: Stream, keep: usize, secrets: &[String]) -> Option<Tap> {
        job.lines.clone().map(|tx| Tap {
            tx,
            stream,
            budget: job.max_output_bytes,
            keep,
            lossless: false,
            mask: secrets.to_vec(),
        })
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn prepare_step(
        &self,
        ws: &Workspace,
        step: &SetupStep,
        base: &BTreeMap<String, String>,
        job: &Job,
    ) -> Result<
        (
            Vec<String>,
            BTreeMap<String, String>,
            PathBuf,
            Duration,
            Vec<String>,
        ),
        String,
    > {
        let mut base = base.clone();
        base.insert("SY_WORKSPACE".into(), ws.ws().display().to_string());
        base.insert("SY_RUN_ID".into(), job.run_id.to_string());
        match step {
            SetupStep::Checkout {
                path,
                url,
                git_ref,
                depth,
                username,
                token_var,
                env,
            } => {
                // An earlier checkout's planted symlink must not send this one outside the
                // workspace: one that stays in it is used, one out of it fails the step (#60).
                let dir = ws.create_dir(path)?;
                let token = token_var.as_ref().and_then(|v| env.get(v));
                let p = checkout::prepare(
                    checkout::Checkout {
                        git: &self.cfg.git.display().to_string(),
                        url,
                        git_ref,
                        depth: *depth,
                        username: username.as_deref(),
                        token: token.map(String::as_str),
                    },
                    base,
                )?;
                Ok((p.argv, p.env, dir, Duration::MAX, p.secrets))
            }
            SetupStep::Run {
                cwd,
                argv,
                env,
                max_duration_ms,
            } => {
                // As a checkout's target: never through a symlink out of the workspace (#60).
                let dir = ws.dir(cwd)?;
                let mut e = base;
                e.extend(env.clone());
                Ok((
                    argv.clone(),
                    e,
                    dir,
                    Duration::from_millis(*max_duration_ms),
                    Vec::new(),
                ))
            }
        }
    }
}

/// Tells whoever listens how step `i` ended (a successful checkout with the commit it left in
/// `cwd`, `git` reading it under the reftable backend), as soon as it did (protocol v4 `setup`,
/// issue #51).
pub(super) async fn report_step(
    job: &Job,
    i: usize,
    git: &Path,
    cwd: &Path,
    ran: &Ran,
    took: Duration,
) {
    let Some(tx) = &job.setup_reports else { return };
    let ok = !ran.timed_out && ran.exit_code == Some(0);
    let checkout = matches!(job.setup.get(i), Some(SetupStep::Checkout { .. }));
    let commit = if ok && checkout {
        checkout::head_commit(git, cwd).await
    } else {
        None
    };
    let _ = tx.send(SetupReport {
        step: i as u32,
        exit_code: ran.exit_code,
        timed_out: ran.timed_out,
        duration_ms: took.as_millis() as u64,
        commit,
    });
}

/// Step `i` never got a process (a bad path or ref, a failed `mkdir` or spawn): reported with
/// no exit code, so the step that ended the job does not read as "not run".
pub(super) fn report_unstarted(job: &Job, i: usize, took: Duration) {
    let Some(tx) = &job.setup_reports else { return };
    let _ = tx.send(SetupReport {
        step: i as u32,
        exit_code: None,
        timed_out: false,
        duration_ms: took.as_millis() as u64,
        commit: None,
    });
}

pub(super) fn append(dst: &mut Captured, src: &Captured, keep: usize) {
    dst.push(&src.kept, keep);
    dst.total += src.total.saturating_sub(src.kept.len() as u64);
}

/// stdout and stderr so far, and every secret the run holds ([`Finished::masks`]).
pub(super) type Streams<'a> = (Captured, Captured, &'a [String]);

pub(super) fn summary(
    (out, err, secrets): Streams<'_>,
    start: Instant,
    queued: Duration,
) -> Finished {
    Finished {
        stdout: out,
        stderr: err,
        masks: secrets.to_vec(),
        duration: start.elapsed(),
        queued,
        ..Finished::default()
    }
}

pub(super) fn setup_failed(
    step: usize,
    message: String,
    exit_code: Option<i32>,
    streams: Streams<'_>,
    start: Instant,
    queued: Duration,
) -> ExecOutcome {
    let mut finished = summary(streams, start, queued);
    finished.exit_code = exit_code;
    ExecOutcome::SetupFailed {
        step: step as u32,
        message,
        finished,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_carries_every_secret_to_mask() {
        let secrets = ["dXNlcjp0b2s=".to_owned()];
        let f = summary(
            (Captured::default(), Captured::default(), &secrets),
            Instant::now(),
            Duration::ZERO,
        );
        assert_eq!(f.masks, secrets);
    }
}
