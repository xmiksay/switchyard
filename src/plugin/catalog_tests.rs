//! The built-in plugins: every one validates, its presets verify the services' documented
//! samples, and its normalizer turns a realistic delivery into the documented shape.

use chrono::{TimeZone, Utc};
use http::{HeaderMap, HeaderValue};
use serde_json::{Value, json};

use super::*;
use crate::trigger::verify::verify;

fn entry(name: &str) -> CatalogEntry {
    load().entries.remove(name).expect("a built-in plugin")
}

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (k, v) in pairs {
        h.insert(*k, HeaderValue::from_str(v).expect("ascii"));
    }
    h
}

/// Runs plugin `name`'s `<name>-normalize` on `event()` as the hook would deliver it; the value
/// must conform to the script's `output_schema` (Fáze 10).
fn normalize(name: &str, event: Value) -> Value {
    let e = entry(name);
    let script = &e.manifest.pack.scripts[&format!("{name}-normalize")];
    let text = serde_json::to_string(&event.to_string()).expect("json");
    let source = format!("let event = {text};\n{}", script.source);
    let value = crate::script::engine::eval_for_test(&source).expect("the normalizer runs");
    let schema = script
        .output_schema
        .as_ref()
        .expect("a plugin script has a schema");
    if let Err(errors) = crate::schema::output::validate(schema, &value) {
        panic!("{name}: {errors:?} in {value}");
    }
    value
}

#[test]
fn every_built_in_plugin_validates() {
    let catalog = load();
    assert!(catalog.broken.is_empty(), "{:?}", catalog.broken);
    for name in ["github", "gitlab", "slack", "telegram"] {
        assert!(catalog.entries.contains_key(name), "{name} is built in");
    }
}

#[test]
fn the_github_preset_verifies_githubs_documented_sample() {
    // docs.github.com "Validating webhook deliveries", test values.
    let verify_doc = entry("github")
        .manifest
        .hook_verify("github-events")
        .expect("verify");
    let sig = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
    let h = headers(&[("x-hub-signature-256", sig)]);
    let secret = b"It's a Secret to Everybody";
    assert!(verify(&verify_doc, secret, &h, b"Hello, World!", Utc::now()).is_ok());
    assert!(verify(&verify_doc, secret, &h, b"Hello, World?", Utc::now()).is_err());
}

#[test]
fn the_github_normalizer_shapes_an_issue_comment_and_a_push() {
    let comment = json!({
        "type": "issue_comment", "delivery_id": "d", "headers": {},
        "body": {
            "action": "created",
            "issue": {"number": 42, "title": "T", "html_url": "https://github.com/o/r/issues/42",
                      "pull_request": {"url": "x"}, "assignees": [{"login": "a"}],
                      "labels": [{"name": "bug"}]},
            "comment": {"id": 9, "body": "hi"},
            "repository": {"full_name": "o/r", "name": "r", "owner": {"login": "o"},
                           "default_branch": "main"},
            "sender": {"login": "octocat"}
        }
    });
    assert_eq!(
        normalize("github", comment),
        json!({"type": "issue_comment", "action": "created", "repo": "o/r", "owner": "o",
               "name": "r", "number": 42, "is_pull": true, "title": "T", "sender": "octocat",
               "comment": "hi", "comment_id": 9, "assignees": ["a"], "newly_assigned": [],
               "labels": ["bug"], "newly_labeled": [], "head_ref": null, "base_ref": null,
               "default_branch": "main", "url": "https://github.com/o/r/issues/42"})
    );
    // Fáze 10: what this event added, and a review's text as the comment.
    let assigned = json!({"type": "issues", "body": {"action": "assigned",
        "assignee": {"login": "bot"}, "issue": {"number": 1, "assignees": [{"login": "bot"}]}}});
    assert_eq!(
        normalize("github", assigned)["newly_assigned"],
        json!(["bot"])
    );
    let labeled = json!({"type": "issues", "body": {"action": "labeled",
        "label": {"name": "agent"}, "issue": {"number": 1}}});
    assert_eq!(
        normalize("github", labeled)["newly_labeled"],
        json!(["agent"])
    );
    let review = json!({"type": "pull_request_review", "body": {"action": "submitted",
        "review": {"id": 5, "body": "needs tests"},
        "pull_request": {"number": 3, "head": {"ref": "feat"}, "base": {"ref": "main"}}}});
    let review = normalize("github", review);
    assert_eq!(
        (&review["comment"], &review["head_ref"], &review["is_pull"]),
        (&json!("needs tests"), &json!("feat"), &json!(true))
    );
    let push = json!({
        "type": "push", "delivery_id": "d", "headers": {},
        "body": {"ref": "refs/heads/main", "repository": {"full_name": "o/r"},
                 "sender": {"login": "octocat"}}
    });
    let push = normalize("github", push);
    assert_eq!(
        (&push["number"], &push["repo"]),
        (&Value::Null, &json!("o/r"))
    );
}

#[test]
fn the_gitlab_preset_compares_the_token_header() {
    let verify_doc = entry("gitlab")
        .manifest
        .hook_verify("gitlab-events")
        .expect("verify");
    let good = headers(&[("x-gitlab-token", "hook-secret")]);
    let bad = headers(&[("x-gitlab-token", "nope")]);
    assert!(verify(&verify_doc, b"hook-secret", &good, b"{}", Utc::now()).is_ok());
    assert!(verify(&verify_doc, b"hook-secret", &bad, b"{}", Utc::now()).is_err());
    assert!(
        verify(
            &verify_doc,
            b"hook-secret",
            &HeaderMap::new(),
            b"{}",
            Utc::now()
        )
        .is_err()
    );
}

#[test]
fn the_gitlab_normalizer_shapes_a_merge_request_and_a_note() {
    let mr = json!({
        "type": "Merge Request Hook", "delivery_id": "d", "headers": {},
        "body": {
            "object_kind": "merge_request",
            "user": {"username": "jdoe"},
            "project": {"path_with_namespace": "group/repo"},
            "object_attributes": {"iid": 7, "action": "open",
                                  "url": "https://gitlab.com/group/repo/-/merge_requests/7"}
        }
    });
    assert_eq!(
        normalize("gitlab", mr),
        json!({"type": "merge_request", "action": "open", "project": "group/repo", "iid": 7,
               "is_merge_request": true, "title": null, "user": "jdoe", "note": null,
               "note_id": null, "assignees": [], "newly_assigned": [], "labels": [],
               "newly_labeled": [], "source_branch": null, "target_branch": null,
               "default_branch": null,
               "url": "https://gitlab.com/group/repo/-/merge_requests/7"})
    );
    let note = json!({
        "type": "Note Hook", "delivery_id": "d", "headers": {},
        "body": {
            "object_kind": "note",
            "user": {"username": "jdoe"},
            "project": {"path_with_namespace": "group/repo"},
            "merge_request": {"iid": 7, "source_branch": "feat", "target_branch": "main"},
            "object_attributes": {"id": 4, "note": "LGTM", "noteable_type": "MergeRequest",
                                  "action": "create", "url": "https://gitlab.com/n/1"}
        }
    });
    let note = normalize("gitlab", note);
    assert_eq!(
        (
            &note["iid"],
            &note["note"],
            &note["note_id"],
            &note["action"]
        ),
        (&json!(7), &json!("LGTM"), &json!(4), &json!("create"))
    );
    assert_eq!(
        (&note["is_merge_request"], &note["source_branch"]),
        (&json!(true), &json!("feat"))
    );
    // Fáze 10: assignees and labels this update added (`changes`).
    let issue = json!({"type": "Issue Hook", "body": {"object_kind": "issue",
        "object_attributes": {"iid": 3, "action": "update"},
        "assignees": [{"username": "bot"}, {"username": "c"}], "labels": [{"title": "agent"}],
        "changes": {"assignees": {"previous": [{"username": "c"}],
                                  "current": [{"username": "bot"}, {"username": "c"}]},
                    "labels": {"previous": [], "current": [{"title": "agent"}]}}}});
    let issue = normalize("gitlab", issue);
    assert_eq!(
        (
            &issue["newly_assigned"],
            &issue["newly_labeled"],
            &issue["assignees"]
        ),
        (&json!(["bot"]), &json!(["agent"]), &json!(["bot", "c"]))
    );
}

#[test]
fn the_slack_preset_verifies_slacks_documented_sample_within_its_window() {
    // api.slack.com "Verifying requests from Slack", the worked example.
    let verify_doc = entry("slack")
        .manifest
        .hook_verify("slack-events")
        .expect("verify");
    let body = "token=xyzz0WbapA4vBCDEFasx0q6G&team_id=T1DC2JH3J&team_domain=testteamnow&channel_id=G8PSS9T3V&channel_name=foobar&user_id=U2CERLKJA&user_name=roadrunner&command=%2Fwebhook-collect&text=&response_url=https%3A%2F%2Fhooks.slack.com%2Fcommands%2FT1DC2JH3J%2F397700885554%2F96rGlfmibIGlgcZRskXaIFfN&trigger_id=398738663015.47445629121.803a0bc887a14d10d2c447fce8b6703c";
    let h = headers(&[
        (
            "x-slack-signature",
            "v0=a2114d57b48eac39b9ad189dd8316235a7b4a8d21a10bd27519666489c69b503",
        ),
        ("x-slack-request-timestamp", "1531420618"),
    ]);
    let secret = b"8f742231b10e8888abcd99yyyzzz85a5";
    let at = |offset: i64| {
        Utc.timestamp_opt(1_531_420_618 + offset, 0)
            .single()
            .expect("time")
    };
    assert!(verify(&verify_doc, secret, &h, body.as_bytes(), at(0)).is_ok());
    assert!(verify(&verify_doc, secret, &h, body.as_bytes(), at(299)).is_ok());
    assert!(verify(&verify_doc, secret, &h, body.as_bytes(), at(301)).is_err());
    assert!(verify(&verify_doc, b"other", &h, body.as_bytes(), at(0)).is_err());
    // The URL handshake is answered only after this verification (R5/O2).
    let challenge = json!({"type": "url_verification", "challenge": "c"});
    assert_eq!(
        crate::trigger::delivery::challenge_answer(&verify_doc, &challenge).as_deref(),
        Some("c")
    );
}

#[test]
fn the_slack_normalizer_shapes_a_message_event() {
    let event = json!({
        "type": "message", "delivery_id": "d", "headers": {},
        "body": {"type": "event_callback", "event": {
            "type": "message", "user": "U1", "channel": "C1", "text": "hi",
            "ts": "1.2", "thread_ts": "1.0"
        }}
    });
    assert_eq!(
        normalize("slack", event),
        json!({"type": "message", "user": "U1", "channel": "C1", "text": "hi",
               "thread": "1.0", "ts": "1.2"})
    );
}

#[test]
fn the_telegram_preset_compares_the_secret_token_header() {
    let verify_doc = entry("telegram")
        .manifest
        .hook_verify("telegram-updates")
        .expect("verify");
    let good = headers(&[("x-telegram-bot-api-secret-token", "abc")]);
    assert!(verify(&verify_doc, b"abc", &good, b"{}", Utc::now()).is_ok());
    assert!(verify(&verify_doc, b"abd", &good, b"{}", Utc::now()).is_err());
}

#[test]
fn the_telegram_token_goes_into_the_path_and_the_normalizer_shapes_a_message() {
    let e = entry("telegram");
    let Some(super::super::ConfigItem::Token(t)) = e.manifest.config.get("token") else {
        panic!("a token config");
    };
    assert_eq!(
        t.placement(),
        Some(crate::model::CredentialPlacement::PathPrefix)
    );
    assert_eq!(t.value_template, "/bot{token}");
    let update = json!({
        "type": null, "delivery_id": "d", "headers": {},
        "body": {"update_id": 1, "message": {
            "message_id": 5, "from": {"id": 9, "username": "alice"},
            "chat": {"id": -100, "type": "group"}, "text": "/start"
        }}
    });
    assert_eq!(
        normalize("telegram", update),
        json!({"chat_id": "-100", "from": "alice", "text": "/start", "message_id": 5})
    );
}

#[test]
fn the_telegram_normalizer_output_binds_into_telegram_notify() {
    // The documented handler passes the normalized chat_id straight to telegram-notify, so the
    // two scripts' types must agree.
    let update = json!({
        "type": null, "delivery_id": "d", "headers": {},
        "body": {"update_id": 1, "message": {
            "message_id": 5, "chat": {"id": -100}, "text": "hi"
        }}
    });
    let u = normalize("telegram", update);
    let e = entry("telegram");
    let notify = &e.manifest.pack.scripts["telegram-notify"];
    let args = json!({"chat_id": u["chat_id"], "text": "pong"});
    let params: Vec<_> = notify
        .params
        .iter()
        .map(|p| crate::pack::convert::param_from_pack(p).expect("a valid param"))
        .collect();
    let bound = crate::schema::bind_args(&params, &args).expect("notify accepts it");
    assert_eq!(bound["chat_id"], json!("-100"));
}
