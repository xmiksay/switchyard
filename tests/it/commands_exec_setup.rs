//! The local executor's Fáze 7 half against real processes (no database): setup steps run in
//! the workspace before the main process and the first failing one ends the job; a `checkout`
//! fetches over HTTP with the credential only in that process's environment (never in
//! `.git/config`) and reports the commit it checked out (protocol v4); `$SY_RESULT` and
//! `$SY_STATE` are read back after the process; a step's `cwd` never leads out of the workspace
//! through a planted symlink (#60).

use std::collections::BTreeMap;
use std::time::Duration;

use switchyard::command::output;
use switchyard::exec::ExecOutcome;
use switchyard::runner::protocol::{JobMain, SetupStep};

use crate::exec_support;

use exec_support::*;

fn run_step(script: &str) -> SetupStep {
    SetupStep::Run {
        cwd: String::new(),
        argv: vec!["/bin/sh".into(), "-e".into(), "-c".into(), script.into()],
        env: BTreeMap::new(),
        max_duration_ms: 5000,
    }
}

#[tokio::test]
async fn setup_runs_first_and_a_failing_step_stops_the_job() {
    let (exec, _) = executor(2);
    let mut j = job("cat prepared; printf '{\"ok\":true}' > \"$SY_RESULT\"");
    j.setup = vec![run_step("echo from-setup > prepared")];
    let f = finished(&exec, j).await;
    assert_eq!(f.exit_code, Some(0), "{}", text(&f.stderr));
    assert_eq!(text(&f.stdout), "from-setup\n");
    assert_eq!(text(f.result.as_ref().expect("result")), "{\"ok\":true}");
    assert!(f.state.is_none());

    let mut j = job("echo main-ran");
    j.setup = vec![
        run_step("echo one"),
        run_step("exit 3"),
        run_step("echo never"),
    ];
    match run(&exec, j).await {
        ExecOutcome::SetupFailed { step, finished, .. } => {
            assert_eq!(step, 1);
            assert_eq!(finished.exit_code, Some(3));
            assert_eq!(text(&finished.stdout), "one\n");
        }
        other => panic!("{other:?}"),
    }
}

/// #60: a step's `cwd` through a symlink a step before planted is used while the link stays in
/// the workspace, and fails the job — naming the link, nothing written — when it leads out.
#[tokio::test]
async fn a_setup_cwd_never_follows_a_symlink_out_of_the_workspace() {
    let (exec, _) = executor(2);
    let outside = crate::agent_support::outside::Outside::new().expect("outside");
    let plant = format!(
        "mkdir sub && ln -s sub in && ln -s '{}' out",
        outside.0.display()
    );
    let in_dir = |dir: &str| {
        let mut step = run_step("touch here");
        if let SetupStep::Run { cwd, .. } = &mut step {
            *cwd = dir.into();
        }
        step
    };
    let mut j = job("test -f sub/here && test -L in");
    j.setup = vec![run_step(&plant), in_dir("in")];
    let f = finished(&exec, j).await;
    assert_eq!(f.exit_code, Some(0), "{}", text(&f.stderr));

    let mut j = job("true");
    j.setup = vec![run_step(&plant), in_dir("out")];
    match run(&exec, j).await {
        ExecOutcome::SetupFailed { step, message, .. } => {
            assert_eq!(step, 1);
            assert!(
                message.contains("out is a symlink pointing outside the workspace"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
    outside.untouched();
}

/// A step that never gets a process (here a path out of the workspace) is still reported, with
/// no exit code: the step that ended the job does not read as "not run" (issue #51).
#[tokio::test]
async fn a_step_that_cannot_start_is_reported() {
    let (exec, _) = executor(2);
    let mut j = job("true");
    let mut outside = run_step("true");
    if let SetupStep::Run { cwd, .. } = &mut outside {
        *cwd = "../outside".into();
    }
    j.setup = vec![run_step("true"), outside];
    let (reports_tx, mut reports) = tokio::sync::mpsc::unbounded_channel();
    j.setup_reports = Some(reports_tx);
    match run(&exec, j).await {
        ExecOutcome::SetupFailed { step, message, .. } => {
            assert_eq!(step, 1);
            assert!(message.contains("workspace"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    let first = reports.try_recv().expect("the first step's report");
    assert_eq!((first.step, first.exit_code), (0, Some(0)));
    let failed = reports.try_recv().expect("the unstarted step's report");
    assert_eq!((failed.step, failed.exit_code), (1, None));
    assert!(!failed.timed_out && failed.commit.is_none(), "{failed:?}");
    assert!(reports.try_recv().is_err());
}

#[tokio::test]
async fn a_slow_step_times_out_as_a_setup_failure() {
    let (exec, _) = executor(2);
    let mut j = job("true");
    let mut step = run_step("sleep 30");
    if let SetupStep::Run {
        max_duration_ms, ..
    } = &mut step
    {
        *max_duration_ms = 300;
    }
    j.setup = vec![step];
    match run(&exec, j).await {
        ExecOutcome::SetupFailed { finished, .. } => assert!(finished.timed_out),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_state_file_is_offered_and_read_back() {
    let (exec, _) = executor(2);
    let mut j = job("echo \"ci/n=$SY_STATE_CI_N\" > \"$SY_STATE\"");
    if let JobMain::Command {
        state_file, env, ..
    } = &mut j.main
    {
        *state_file = true;
        env.insert("SY_STATE_CI_N".into(), "41".into());
    }
    let f = finished(&exec, j).await;
    assert_eq!(text(f.state.as_ref().expect("state")), "ci/n=41\n");
}

#[tokio::test]
async fn a_checkout_sends_the_token_but_never_stores_it() {
    let token = "gittok-5551";
    let basic = base64_basic("x-access-token", token);
    let server = git::serve(Some(format!("Basic {basic}"))).await;
    let (exec, _) = executor(2);
    let mut j = job(
        "cat app/README.md; git -C app config --list; grep -r gittok app/.git && echo LEAK || true; \
         echo \"head=$(git -C app rev-parse HEAD)\"",
    );
    let (reports_tx, mut reports) = tokio::sync::mpsc::unbounded_channel();
    j.setup_reports = Some(reports_tx);
    if let JobMain::Command { argv, .. } = &mut j.main {
        // `git` lives in PATH for the main process too.
        argv[2] = format!("PATH=/usr/bin:/bin; {}", argv[2]);
    }
    j.setup = vec![SetupStep::Checkout {
        path: "app".into(),
        url: server.url.clone(),
        git_ref: "main".into(),
        depth: None,
        username: None,
        token_var: Some("SY_GIT_TOKEN".into()),
        env: BTreeMap::from([("SY_GIT_TOKEN".into(), token.into())]),
    }];
    j.mask = ["SY_GIT_TOKEN".to_owned()].into();
    j.max_duration = Duration::from_secs(30);
    let f = finished(&exec, j).await;
    let out = text(&f.stdout);
    assert_eq!(f.exit_code, Some(0), "{out}\n{}", text(&f.stderr));
    assert!(out.contains("hello from git"), "{out}");
    assert!(out.contains("$ git fetch --no-tags origin main"), "{out}");
    assert!(
        !out.contains("LEAK") && !out.contains(token) && !out.contains(&basic),
        "{out}"
    );
    // Protocol v4 (issue #51): the step's end and the commit the checkout left in HEAD.
    let report = reports.try_recv().expect("a setup report");
    assert_eq!((report.step, report.exit_code), (0, Some(0)));
    let commit = report.commit.expect("the checked-out commit");
    assert!(out.contains(&format!("head={commit}")), "{commit} {out}");
    assert!(reports.try_recv().is_err(), "one step, one report");

    // Without the credential the server refuses: a setup failure.
    let mut j = job("true");
    j.setup = vec![SetupStep::Checkout {
        path: "app".into(),
        url: server.url.clone(),
        git_ref: "main".into(),
        depth: None,
        username: None,
        token_var: None,
        env: BTreeMap::new(),
    }];
    let (reports_tx, mut reports) = tokio::sync::mpsc::unbounded_channel();
    j.setup_reports = Some(reports_tx);
    assert!(matches!(
        run(&exec, j).await,
        ExecOutcome::SetupFailed { step: 0, .. }
    ));
    let failed = reports.try_recv().expect("the failed step's report");
    assert!(
        failed.exit_code != Some(0) && failed.commit.is_none(),
        "{failed:?}"
    );
    let _ = output::MASK;
}

fn base64_basic(user: &str, token: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{token}"))
}
