//! `GET /skill/switchyard.zip` (issue #48): public, a deterministic zip rooted at `switchyard/`
//! holding `SKILL.md` for this server's version and its reference files.

use crate::common::ScratchDb;

use anyhow::{Context, Result};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use switchyard::config::Config;
use switchyard::server::skill::zip;
use switchyard::server::{AppState, build_router};
use tower::ServiceExt;

async fn download(state: &AppState) -> Result<(StatusCode, HeaderMap, Bytes)> {
    // A bogus cookie and bearer change nothing: the route reads neither.
    let req = Request::get("/skill/switchyard.zip")
        .header(header::COOKIE, "sy_session=bogus")
        .header(header::AUTHORIZATION, "Bearer bogus")
        .body(Body::empty())?;
    let resp = build_router(state.clone()).oneshot(req).await?;
    let (parts, body) = resp.into_parts();
    Ok((
        parts.status,
        parts.headers,
        body.collect().await?.to_bytes(),
    ))
}

#[tokio::test]
async fn the_skill_downloads_without_a_credential() -> Result<()> {
    let db = ScratchDb::create().await?;
    let state = db.app_state(Config::for_tests());

    let (status, headers, body) = download(&state).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/zip");
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"switchyard.zip\""
    );

    let files = zip::read(&body)?;
    assert!(
        files.keys().all(|k| k.starts_with("switchyard/")),
        "{files:?}"
    );
    let skill = std::str::from_utf8(files.get("switchyard/SKILL.md").context("SKILL.md")?)?;
    let front = skill
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .context("frontmatter")?
        .0;
    assert!(front.lines().any(|l| l == "name: switchyard"), "{front}");
    assert!(
        front.lines().any(|l| l.starts_with("description: ")),
        "{front}"
    );
    let version = env!("CARGO_PKG_VERSION");
    assert!(
        skill.contains(&format!("switchyard {version}")),
        "SKILL.md names another version"
    );
    for reference in [
        "model",
        "workflow",
        "handoff",
        "calling",
        "triggers",
        "commands-agents",
        "scripting",
        "scripting_agents",
        "scripting_commands",
        "scripting_endpoint",
        "scripting_triggers",
    ] {
        let path = format!("switchyard/reference/{reference}.md");
        assert!(files.contains_key(&path), "{path} missing");
        assert!(
            skill.contains(&format!("reference/{reference}.md")),
            "SKILL.md omits {path}"
        );
    }

    let (_, _, again) = download(&state).await?;
    assert_eq!(body, again, "two downloads differ");
    db.teardown().await
}
