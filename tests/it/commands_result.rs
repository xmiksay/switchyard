//! A command's result, state and setup end to end (roadmap Fáze 7, Rozhodnutí 7): `$SY_RESULT`
//! must be strict JSON matching `output_schema` (else `output_schema_violation`); declared state
//! keys arrive as `SY_STATE_*` and `$SY_STATE` writes land only for a successful run, all or
//! nothing, with CAS for a key read and written (`state_conflict`); a `checkout` with a `token`
//! instance runs on the runner with the token nowhere in the runs, and a URL off the instance's
//! origin is refused at approval (I5).

use crate::command_support;
use crate::common;
use crate::exec_support::git;
use crate::nested_support;

use std::collections::BTreeSet;

use anyhow::Result;
use axum::http::Method;
use serde_json::{Value, json};

use common::versions;
use nested_support::slug;
use switchyard::model::{
    CheckoutStep, GitRef, Origin, Scope, Service, SetupStep, StateWrite, StateWriteOutcome,
};

use command_support::{all_run_text, command, test_run, world};

fn counter(name: &str, pre: &str) -> switchyard::model::CommandDef {
    let mut c = command(
        name,
        &[
            pre,
            "n=$(( ${SY_STATE_CI_N:-0} + 1 ))",
            "echo \"ci/n=$n\" > \"$SY_STATE\"",
            "echo \"$n\" > \"$SY_RESULT\"",
        ],
        Vec::new(),
    );
    c.state.read = BTreeSet::from(["ci/n".to_owned()]);
    c.state.write = BTreeSet::from(["ci/n".to_owned()]);
    c.output_schema = json!({"type": "integer"});
    c
}

async fn n(w: &nested_support::World) -> Result<Option<Value>> {
    Ok(w.stores
        .state()
        .get(Scope::Space, "ci", "n")
        .await?
        .and_then(|e| e.value))
}

#[tokio::test]
async fn results_and_state_follow_the_contract() -> Result<()> {
    let w = world().await?;
    let mut bad = command("bad-json", &["echo nope > \"$SY_RESULT\""], Vec::new());
    bad.output_schema = json!({});
    let mut wrong = command(
        "wrong-shape",
        &["echo '{\"a\": 1}' > \"$SY_RESULT\""],
        Vec::new(),
    );
    wrong.output_schema = json!({"type": "object", "required": ["b"]});
    let mut undeclared = command("undeclared", &["echo 'ci/x=1' > \"$SY_STATE\""], Vec::new());
    undeclared.state.write = BTreeSet::from(["ci/n".to_owned()]);
    versions::put(
        &w.stores,
        w.admin_id,
        vec![
            versions::command(&bad),
            versions::command(&wrong),
            versions::command(&undeclared),
            versions::command(&counter("counter", "true")),
            versions::command(&counter("slow-counter", "sleep 2")),
        ],
    )
    .await?;
    let cookie = w.admin_cookie.clone();

    for slug in ["bad-json", "wrong-shape"] {
        let (_, body) = test_run(&w, &cookie, slug, json!({})).await;
        assert_eq!(body["status"], json!("failed"), "{slug}: {body:?}");
        assert_eq!(body["exec"]["error_kind"], json!("output_schema_violation"));
        assert_eq!(body["exec"]["exit_code"], json!(0));
    }

    let (_, body) = test_run(&w, &cookie, "counter", json!({})).await;
    assert_eq!(body["value"], json!(1), "{body:?}");
    let (_, body) = test_run(&w, &cookie, "counter", json!({})).await;
    assert_eq!(body["value"], json!(2), "{body:?}");
    assert_eq!(n(&w).await?, Some(json!(2)));

    let (_, body) = test_run(&w, &cookie, "undeclared", json!({})).await;
    assert_eq!(
        body["exec"]["error_kind"],
        json!("state_invalid"),
        "{body:?}"
    );

    // Someone writes the key while the run works on its stale copy: nothing is written.
    let racing = {
        let state = w.stores.state();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            state
                .set(
                    Scope::Space,
                    "ci",
                    "n",
                    StateWrite::Value(json!(40)),
                    None,
                    100,
                )
                .await
        })
    };
    let (_, body) = test_run(&w, &cookie, "slow-counter", json!({})).await;
    assert!(matches!(racing.await?, Ok(StateWriteOutcome::Written(_))));
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("state_conflict"));
    assert_eq!(n(&w).await?, Some(json!(40)));
    w.db.teardown().await
}

#[tokio::test]
async fn a_checkout_uses_its_instance_and_stays_on_its_origin() -> Result<()> {
    let w = world().await?;
    let token = "git-secret-7781";
    let basic = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"))
    };
    let server = git::serve(Some(format!("Basic {basic}"))).await;
    let base_url: url::Url = server.origin.parse()?;
    let gitsvc = Service {
        scope: Scope::Space,
        slug: slug("gitsvc"),
        base_url: base_url.clone(),
        origin_allowlist: BTreeSet::from([Origin::of(&base_url)?]),
        default_headers: Default::default(),
        timeout_ms: 5000,
        max_concurrency: 1,
        rate_limit_per_min: None,
        max_response_bytes: 1000,
    };
    versions::put(&w.stores, w.admin_id, vec![versions::service(&gitsvc, &[])]).await?;
    let cookie = w.admin_cookie.clone();
    for (path, body) in [
        (
            "/api/authorizations",
            json!({"slug": "git-tok", "scope": "space", "kind": "token", "credential": token}),
        ),
        (
            "/api/instances",
            json!({"slug": "git-inst", "scope": "space", "service": "gitsvc", "authorization": "git-tok"}),
        ),
    ] {
        let (status, b) = w
            .json(Method::POST, path, None, Some(&cookie), Some(body))
            .await;
        assert!(status.is_success(), "{status} {b:?}");
    }
    versions::approve_all(&w.stores, w.admin_id).await?;

    let step = |url: &str| {
        SetupStep::Checkout(CheckoutStep {
            url: url.to_owned(),
            git_ref: GitRef::Static("main".into()),
            path: "app".into(),
            depth: None,
            auth: Some("git-inst".into()),
            username: None,
        })
    };
    let mut clone = command(
        "clone",
        &["printf '\"%s\"' \"$(cat app/README.md)\" > \"$SY_RESULT\""],
        Vec::new(),
    );
    clone.setup = vec![step(&server.url)];
    versions::put(&w.stores, w.admin_id, vec![versions::command(&clone)]).await?;
    let (_, body) = test_run(&w, &cookie, "clone", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!("hello from git"));
    let text = all_run_text(&w).await?;
    assert!(
        !text.contains(token) && !text.contains(&basic),
        "the git credential reached a run"
    );

    // I5: the instance's token never goes to another host.
    let mut evil = command("evil-clone", &["true"], Vec::new());
    evil.setup = vec![step("https://evil.example/r.git")];
    let refused = versions::put(&w.stores, w.admin_id, vec![versions::command(&evil)]).await;
    let message = format!(
        "{:#}",
        refused.expect_err("approval refuses an off-origin checkout")
    );
    assert!(message.contains("I5"), "{message}");

    // Fáze 10: a URL template — the repository comes from a patterned param, the origin stays.
    let mut repo = command_support::param("repo", true);
    repo.pattern = Some("[a-z]+".into());
    let mut any = command(
        "clone-any",
        &["printf '\"%s\"' \"$(cat app/README.md)\" > \"$SY_RESULT\""],
        vec![repo],
    );
    any.setup = vec![step(&format!("{}/{{repo}}.git", server.origin))];
    versions::put(&w.stores, w.admin_id, vec![versions::command(&any)]).await?;
    let (_, body) = test_run(&w, &cookie, "clone-any", json!({"repo": "repo"})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!("hello from git"));

    // A placeholder in the host would move the token to another origin: refused on save.
    let mut host = command("host-clone", &["true"], vec![]);
    host.setup = vec![step("https://{repo}.example/r.git")];
    let refused = versions::put(&w.stores, w.admin_id, vec![versions::command(&host)]).await;
    let message = format!("{:#}", refused.expect_err("a host placeholder is refused"));
    assert!(message.contains("path"), "{message}");
    w.db.teardown().await
}

/// A scope variable in `$SY_RESULT` (#59): only inside strings the result is masked as JSON and
/// still parses; one touching a number (`901234567` beside `01234567`) masks the text, which
/// then fails as no JSON — never a stored number that shows part of the secret.
#[tokio::test]
async fn a_result_is_masked_as_json_only_when_its_secrets_are_in_strings() -> Result<()> {
    let w = world().await?;
    w.stores
        .var()
        .set(
            Scope::Space,
            "NUM",
            // Eight bytes and, with its leading zero, no JSON number: masked (#72).
            &switchyard::secret::Secret::for_tests("01234567"),
            Some(w.admin_id),
        )
        .await?;
    let in_strings = command(
        "in-strings",
        &["printf '{\"count\": 1423, \"s\": \"x%s\"}' \"$NUM\" > \"$SY_RESULT\""],
        Vec::new(),
    );
    let in_number = command(
        "in-number",
        &["printf '{\"count\": 9%s}' \"$NUM\" > \"$SY_RESULT\""],
        Vec::new(),
    );
    let mut defs = Vec::new();
    for mut c in [in_strings, in_number] {
        c.vars = BTreeSet::from(["NUM".to_owned()]);
        c.output_schema = json!({
            "type": "object",
            "required": ["count"],
            "properties": {"count": {"type": "integer"}},
        });
        defs.push(versions::command(&c));
    }
    versions::put(&w.stores, w.admin_id, defs).await?;
    let (_, body) = test_run(&w, &w.admin_cookie, "in-strings", json!({})).await;
    assert_eq!(body["status"], json!("succeeded"), "{body:?}");
    assert_eq!(body["value"], json!({"count": 1423, "s": "x***"}));
    let (_, body) = test_run(&w, &w.admin_cookie, "in-number", json!({})).await;
    assert_eq!(body["status"], json!("failed"), "{body:?}");
    assert_eq!(body["exec"]["error_kind"], json!("output_schema_violation"));
    assert!(!body.to_string().contains("01234567"), "{body}");
    w.db.teardown().await
}
