use super::*;
use chrono::TimeZone;
use http::HeaderValue;
use serde_json::json;

fn spec(doc: serde_json::Value) -> Verify {
    serde_json::from_value::<Verify>(doc)
        .expect("a verify document")
        .normalize()
        .expect("valid")
}

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (k, v) in pairs {
        h.insert(*k, HeaderValue::from_str(v).expect("header value"));
    }
    h
}

fn github() -> Verify {
    spec(json!({
        "preset": "hmac", "header": "X-Hub-Signature-256", "algorithm": "sha256",
        "encoding": "hex", "prefix": "sha256="
    }))
}

// GitHub's documented test vector ("Validating webhook deliveries").
const GH_SECRET: &[u8] = b"It's a Secret to Everybody";
const GH_SIG: &str = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

#[test]
fn github_signature_vector_verifies() {
    let h = headers(&[("x-hub-signature-256", GH_SIG)]);
    assert_eq!(
        verify(&github(), GH_SECRET, &h, b"Hello, World!", Utc::now()),
        Ok(())
    );
}

#[test]
fn a_changed_body_a_wrong_secret_or_no_header_fail() {
    let h = headers(&[("x-hub-signature-256", GH_SIG)]);
    let now = Utc::now();
    assert_eq!(
        verify(&github(), GH_SECRET, &h, b"Hello, World?", now),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        verify(&github(), b"other", &h, b"Hello, World!", now),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        verify(
            &github(),
            GH_SECRET,
            &HeaderMap::new(),
            b"Hello, World!",
            now
        ),
        Err(VerifyError::MissingHeader)
    );
    let bad = headers(&[("x-hub-signature-256", "sha256=zz")]);
    assert_eq!(
        verify(&github(), GH_SECRET, &bad, b"Hello, World!", now),
        Err(VerifyError::BadEncoding("hex"))
    );
    let no_prefix = headers(&[("x-hub-signature-256", &GH_SIG[7..])]);
    assert_eq!(
        verify(&github(), GH_SECRET, &no_prefix, b"Hello, World!", now),
        Err(VerifyError::Mismatch)
    );
}

fn slack() -> Verify {
    spec(json!({
        "preset": "hmac", "header": "X-Slack-Signature", "algorithm": "sha256",
        "encoding": "hex", "prefix": "v0=",
        "timestamp": {"header": "X-Slack-Request-Timestamp", "window_secs": 300,
                      "signed": "v0:{timestamp}:{body}"}
    }))
}

// Slack's documented example ("Verifying requests from Slack").
const SLACK_SECRET: &[u8] = b"8f742231b10e8888abcd99yyyzzz85a5";
const SLACK_BODY: &str = "token=xyzz0WbapA4vBCDEFasx0q6G&team_id=T1DC2JH3J&team_domain=testteamnow&channel_id=G8PSS9T3V&channel_name=foobar&user_id=U2CERLKJA&user_name=roadrunner&command=%2Fwebhook-collect&text=&response_url=https%3A%2F%2Fhooks.slack.com%2Fcommands%2FT1DC2JH3J%2F397700885554%2F96rGlfmibIGlgcZRskXaIFfN&trigger_id=398738663015.47445629121.803a0bc887a14d10d2c447fce8b6703c";
const SLACK_SIG: &str = "v0=a2114d57b48eac39b9ad189dd8316235a7b4a8d21a10bd27519666489c69b503";

#[test]
fn slack_signed_timestamp_vector_verifies_inside_the_window_only() {
    let h = headers(&[
        ("x-slack-signature", SLACK_SIG),
        ("x-slack-request-timestamp", "1531420618"),
    ]);
    let at = |secs| Utc.timestamp_opt(secs, 0).single().expect("a time");
    let body = SLACK_BODY.as_bytes();
    assert_eq!(
        verify(&slack(), SLACK_SECRET, &h, body, at(1531420618 + 299)),
        Ok(())
    );
    assert_eq!(
        verify(&slack(), SLACK_SECRET, &h, body, at(1531420618 + 301)),
        Err(VerifyError::Stale)
    );
    // A timestamp from the future is as stale as one from the past.
    assert_eq!(
        verify(&slack(), SLACK_SECRET, &h, body, at(1531420618 - 301)),
        Err(VerifyError::Stale)
    );
    let no_ts = headers(&[("x-slack-signature", SLACK_SIG)]);
    assert_eq!(
        verify(&slack(), SLACK_SECRET, &no_ts, body, at(1531420618)),
        Err(VerifyError::BadTimestamp)
    );
}

#[test]
fn an_extreme_timestamp_is_stale_not_an_overflow() {
    let now = Utc.timestamp_opt(1531420618, 0).single().expect("a time");
    for extreme in [i64::MIN, i64::MAX] {
        let ts = extreme.to_string();
        let h = headers(&[
            ("x-slack-signature", SLACK_SIG),
            ("x-slack-request-timestamp", &ts),
        ]);
        assert_eq!(
            verify(&slack(), SLACK_SECRET, &h, SLACK_BODY.as_bytes(), now),
            Err(VerifyError::Stale),
            "{extreme}"
        );
    }
}

#[test]
fn sha512_base64_verifies() {
    let v = spec(json!({
        "preset": "hmac", "header": "x-sig", "algorithm": "sha512", "encoding": "base64"
    }));
    let mut mac = <Hmac<Sha512> as KeyInit>::new_from_slice(b"k").expect("key");
    mac.update(b"{}");
    let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let h = headers(&[("x-sig", &sig)]);
    assert_eq!(verify(&v, b"k", &h, b"{}", Utc::now()), Ok(()));
    assert_eq!(
        verify(&v, b"k", &h, b"{ }", Utc::now()),
        Err(VerifyError::Mismatch)
    );
}

#[test]
fn a_token_matches_only_exactly_and_only_in_its_header() {
    let v = spec(json!({"preset": "token", "header": "X-Gitlab-Token"}));
    let now = Utc::now();
    assert_eq!(
        verify(
            &v,
            b"s3cret",
            &headers(&[("x-gitlab-token", "s3cret")]),
            b"",
            now
        ),
        Ok(())
    );
    for wrong in ["s3cre", "s3cret!", "S3CRET", ""] {
        assert_eq!(
            verify(
                &v,
                b"s3cret",
                &headers(&[("x-gitlab-token", wrong)]),
                b"",
                now
            ),
            Err(VerifyError::Mismatch),
            "{wrong:?}"
        );
    }
    assert_eq!(
        verify(
            &v,
            b"s3cret",
            &headers(&[("authorization", "s3cret")]),
            b"",
            now
        ),
        Err(VerifyError::MissingHeader)
    );
}

#[test]
fn the_signed_template_splices_the_raw_body() {
    assert_eq!(
        signed_message("v0:{timestamp}:{body}", "12", b"a{b}"),
        b"v0:12:a{b}".to_vec()
    );
    assert_eq!(sign_hex_sha256(GH_SECRET, b"Hello, World!"), GH_SIG[7..]);
}
