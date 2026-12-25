use super::*;
use serde_json::json;

fn github() -> Value {
    json!({
        "preset": "hmac", "header": "X-Hub-Signature-256", "algorithm": "sha256",
        "encoding": "hex", "prefix": "sha256=", "delivery_header": "X-GitHub-Delivery",
        "type_header": "X-GitHub-Event", "headers": ["User-Agent"]
    })
}

#[test]
fn a_github_style_document_parses_and_lowercases() {
    let v: Verify = serde_json::from_value(github()).unwrap();
    let v = v.normalize().unwrap();
    assert_eq!(v.secret_headers(), vec!["x-hub-signature-256"]);
    assert_eq!(
        v.kept_headers(),
        vec!["user-agent", "x-github-delivery", "x-github-event"]
    );
}

#[test]
fn the_signature_header_may_not_be_kept() {
    let mut doc = github();
    doc["headers"] = json!(["x-hub-signature-256"]);
    let v: Verify = serde_json::from_value(doc).unwrap();
    let errors = v.normalize().unwrap_err();
    assert!(errors[0].contains("authenticates"), "{errors:?}");
}

#[test]
fn a_token_header_may_not_be_kept_either() {
    let v: Verify = serde_json::from_value(json!({
        "preset": "token", "header": "X-Gitlab-Token", "headers": ["x-gitlab-token"]
    }))
    .unwrap();
    assert!(v.normalize().is_err());
}

#[test]
fn the_signed_template_takes_only_timestamp_and_body() {
    let doc = |signed: &str, window: u32| {
        json!({
            "preset": "hmac", "header": "x-slack-signature", "algorithm": "sha256",
            "encoding": "hex", "prefix": "v0=",
            "timestamp": {"header": "x-slack-request-timestamp", "window_secs": window,
                          "signed": signed}
        })
    };
    let ok: Verify = serde_json::from_value(doc("v0:{timestamp}:{body}", 300)).unwrap();
    assert!(ok.normalize().is_ok());
    for (signed, window) in [
        ("v0:{timestamp}:{secret}:{body}", 300),
        ("v0:{timestamp}", 300),
        ("v0:{timestamp}:{body}", 0),
        ("v0:{timestamp}:{body}", 7200),
    ] {
        let bad: Verify = serde_json::from_value(doc(signed, window)).unwrap();
        assert!(bad.normalize().is_err(), "{signed} / {window}");
    }
}

#[test]
fn limits_are_bounded() {
    assert!(HookLimits::default().problems().is_empty());
    let bad = HookLimits {
        max_attempts: 9,
        max_concurrent: 0,
        ..HookLimits::default()
    };
    assert_eq!(bad.problems().len(), 2);
}
