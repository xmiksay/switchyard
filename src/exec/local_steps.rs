//! The setup half of [`LocalExecutor`] (split from `local.rs`, Fáze 7): one setup step as a
//! process (argv, environment, working directory, time limit, extra secrets), and the helpers
//! that fold each process's output into the job's.

use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{ExecOutcome, Finished, Job, LocalExecutor, Workspace, checkout};
use crate::command::Captured;
use crate::runner::protocol::SetupStep;

impl LocalExecutor {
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
                let dir = ws.in_ws(path)?;
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&dir)
                    .map_err(|e| format!("creating {path:?}: {e}"))?;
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
                let dir = ws.in_ws(cwd)?;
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

pub(super) fn append(dst: &mut Captured, src: &Captured, keep: usize) {
    dst.push(&src.kept, keep);
    dst.total += src.total.saturating_sub(src.kept.len() as u64);
}

/// `c` with every secret masked: what leaves the executor never carries one, including those it
/// added itself (a checkout's git header, the operator's Claude credential) that the lease's
/// own mask cannot know.
pub(super) fn masked(c: Captured, secrets: &[String]) -> Captured {
    let text = crate::command::output::finish(&c, usize::MAX, secrets).text;
    Captured {
        kept: text.into_bytes(),
        total: c.total,
    }
}

/// stdout and stderr so far, and every secret to mask out of them.
pub(super) type Streams<'a> = (Captured, Captured, &'a [String]);

pub(super) fn summary(
    (out, err, secrets): Streams<'_>,
    start: Instant,
    queued: Duration,
) -> Finished {
    Finished {
        stdout: masked(out, secrets),
        stderr: masked(err, secrets),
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
    fn a_summary_masks_every_secret_and_keeps_the_total() {
        let mut out = Captured::default();
        out.push(b"git: Authorization: Basic dXNlcjp0b2s=", usize::MAX);
        let f = summary(
            (out, Captured::default(), &["dXNlcjp0b2s=".to_owned()]),
            Instant::now(),
            Duration::ZERO,
        );
        assert_eq!(f.stdout.kept, b"git: Authorization: Basic ***");
        assert_eq!(f.stdout.total, 38);
    }
}
