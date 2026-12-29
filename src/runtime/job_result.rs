//! What a job's end means for its run (roadmap Fáze 6, 7) — pure, shared by commands and agents.
//!
//! A job that never ran its main process: `expired` (no runner within `queue_ttl`),
//! `spawn_failed`, `interrupted` (its runner went away), `setup_failed` (a setup step failed;
//! `exec.setup = {step, exit_code, timed_out}`). A command that ran (Rozhodnutí 7/Q6, R7/Q7):
//! `timeout` past `max_duration`, `exit` for a non-zero exit code, else its result is
//! `$SY_RESULT` parsed as strict JSON (`null` when not written), validated against the
//! command's `output_schema` — any of that failing is `output_schema_violation`. Exit code,
//! signal, stdout and stderr live only in `runs.exec` (the run's detail), never in the value.

use serde_json::{Value, json};

use crate::command::{Captured, output};
use crate::exec::{ExecOutcome, Finished, RunnerRef};
use crate::store::{RunOutcome, RunState};

use super::body::Body;

/// The body of a run whose job never started.
pub(crate) fn refused(kind: &str, outcome: RunOutcome, message: &str) -> Body {
    Body {
        outcome,
        error: Some(message.to_owned()),
        exec: Some(json!({"backend": "runner", "error_kind": kind})),
        ..Body::default()
    }
}

fn runner(exec: &mut Value, r: &Option<RunnerRef>) {
    if let Some(r) = r {
        exec["runner"] = json!({"id": r.id, "name": r.name});
        if let Some(job) = &r.job {
            exec["runner"]["job"] = json!(job);
        }
        exec["lease_id"] = json!(r.lease);
    }
}

/// Exit code, streams and timings into `exec`.
pub(crate) fn process(exec: &mut Value, f: &Finished, secrets: &[Vec<u8>], max: usize) {
    runner(exec, &f.runner);
    let stdout = output::finish(&f.stdout, max, secrets);
    let stderr = output::finish(&f.stderr, max, secrets);
    exec["exit_code"] = json!(f.exit_code);
    exec["signal"] = json!(f.signal);
    exec["killed_by"] = json!(f.timed_out.then_some("timeout"));
    exec["stdout"] = json!(stdout.text);
    exec["stderr"] = json!(stderr.text);
    exec["stdout_bytes"] = json!(stdout.bytes);
    exec["stderr_bytes"] = json!(stderr.bytes);
    exec["truncated"] = json!({"stdout": stdout.truncated, "stderr": stderr.truncated});
    exec["queued_ms"] = json!(f.queued.as_millis() as u64);
    exec["duration_ms"] = json!(f.duration.as_millis() as u64);
}

/// Marks `exec.truncated.events` when the server cut a stream's live output
/// (`command_output::consume`).
pub(crate) fn events_truncated(body: &mut Body, cut: bool) {
    if let Some(exec) = body.exec.as_mut().filter(|_| cut) {
        exec["truncated"]["events"] = json!(true);
    }
}

/// A job's end that is not a finished main process: `Ok(finished)` when it is.
pub(crate) fn not_finished(
    outcome: ExecOutcome,
    secrets: &[Vec<u8>],
    max: usize,
) -> Result<Finished, Box<Body>> {
    let mut exec = json!({"backend": "runner"});
    match outcome {
        ExecOutcome::Finished(f) => Ok(f),
        ExecOutcome::Expired => {
            exec["error_kind"] = json!("expired");
            Err(Box::new(Body {
                status: Some(RunState::Expired),
                error: Some("expired: no runner took it within its queue_ttl".to_owned()),
                exec: Some(exec),
                ..Body::default()
            }))
        }
        ExecOutcome::SpawnFailed(message) => {
            // A whole backend that is off has its own kind; anything else failed to spawn.
            let kind = ["runners_disabled", "k8s_disabled"]
                .into_iter()
                .find(|k| message.starts_with(k))
                .unwrap_or("spawn_failed");
            exec["error_kind"] = json!(kind);
            let message = output::mask_text(&message, secrets);
            Err(Box::new(Body {
                error: Some(format!("spawn_failed: {message}")),
                exec: Some(exec),
                ..Body::default()
            }))
        }
        ExecOutcome::Interrupted { kind, runner: r } => {
            exec["error_kind"] = json!(kind);
            runner(&mut exec, &r);
            Err(Box::new(Body {
                status: Some(RunState::Interrupted),
                error: Some(format!("interrupted: {kind}: the runner went away mid-run")),
                exec: Some(exec),
                ..Body::default()
            }))
        }
        ExecOutcome::SetupFailed {
            step,
            message,
            finished,
        } => {
            process(&mut exec, &finished, secrets, max);
            exec["error_kind"] = json!("setup_failed");
            exec["setup"] = json!({
                "step": step,
                "exit_code": finished.exit_code,
                "timed_out": finished.timed_out,
            });
            let message = output::mask_text(&message, secrets);
            Err(Box::new(Body {
                outcome: if finished.timed_out {
                    RunOutcome::Timeout
                } else {
                    RunOutcome::Error
                },
                error: Some(format!("setup_failed: {message}")),
                exec: Some(exec),
                ..Body::default()
            }))
        }
    }
}

/// `$SY_RESULT` as strict JSON (`null` when not written), checked against `schema`.
pub(crate) fn parse_result(
    raw: Option<&Captured>,
    schema: &Value,
    secrets: &[Vec<u8>],
    max: usize,
) -> Result<Value, (String, Option<String>)> {
    let value = match raw {
        None => Value::Null,
        Some(c) => {
            let text = output::finish_json(c, max, secrets);
            if text.truncated {
                return Err((
                    format!("$SY_RESULT is larger than {max} bytes"),
                    Some(text.text),
                ));
            }
            match serde_json::from_str::<Value>(text.text.trim()) {
                Ok(v) => v,
                Err(e) => {
                    return Err((
                        format!("$SY_RESULT is not valid JSON: {e}"),
                        Some(text.text),
                    ));
                }
            }
        }
    };
    match crate::schema::output::validate(schema, &value) {
        Ok(()) => Ok(value),
        Err(errors) => Err((
            format!(
                "the result does not match output_schema: {}",
                errors.join("; ")
            ),
            Some(value.to_string()),
        )),
    }
}

/// A violated output contract.
pub(crate) fn violation(mut exec: Value, message: String, raw: Option<String>) -> Body {
    exec["error_kind"] = json!("output_schema_violation");
    if let Some(raw) = raw {
        exec["result_raw"] = json!(raw);
    }
    Body {
        outcome: RunOutcome::Error,
        error: Some(format!("output_schema_violation: {message}")),
        exec: Some(exec),
        ..Body::default()
    }
}

/// A command's finished process (see the module doc).
pub(crate) fn command_finished(
    f: &Finished,
    schema: &Value,
    secrets: &[Vec<u8>],
    max: usize,
) -> Body {
    let mut exec = json!({"backend": "runner"});
    process(&mut exec, f, secrets, max);
    if f.timed_out {
        exec["error_kind"] = json!("timeout");
        return Body {
            outcome: RunOutcome::Timeout,
            error: Some("timeout: the process passed its max_duration and was killed".to_owned()),
            exec: Some(exec),
            ..Body::default()
        };
    }
    if f.exit_code != Some(0) {
        let why = match (f.exit_code, f.signal) {
            (Some(code), _) => format!("the process exited with code {code}"),
            (None, Some(sig)) => format!("the process was killed by signal {sig}"),
            (None, None) => "the process ended without an exit code".to_owned(),
        };
        exec["error_kind"] = json!("exit");
        return Body {
            outcome: RunOutcome::Error,
            error: Some(why),
            exec: Some(exec),
            ..Body::default()
        };
    }
    match parse_result(f.result.as_ref(), schema, secrets, max) {
        Ok(value) => Body {
            outcome: RunOutcome::Ok,
            value: Some(value),
            exec: Some(exec),
            ..Body::default()
        },
        Err((message, raw)) => violation(exec, message, raw),
    }
}

#[cfg(test)]
#[path = "job_result_tests.rs"]
mod tests;
