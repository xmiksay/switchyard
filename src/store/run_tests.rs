//! `run.rs`'s unit tests, split out to keep that file under the workspace's 400-line cap — same
//! `#[path = "..._tests.rs"]` split as `cli::call`/`http::bind`. Everything requiring a real
//! Postgres (batching, the actual `DELETE`, session purge) lives in `tests/retention.rs`
//! instead: `cutoff_for` is the one piece of this file's logic that's pure.

use super::*;

#[test]
fn zero_retention_days_means_keep_forever() {
    assert!(cutoff_for(0).is_none());
}

#[test]
fn nonzero_retention_days_cuts_off_that_many_days_ago() {
    let before = Utc::now() - Duration::days(30);
    let cutoff = cutoff_for(30).expect("nonzero retention has a cutoff");
    let after = Utc::now() - Duration::days(30);
    // `Utc::now()` moves between the two bracketing calls above, so assert a window rather
    // than an exact instant.
    assert!(cutoff >= before && cutoff <= after);
}

#[test]
fn review_visibility_reaches_the_lineage_with_one_bound_value_per_slug() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: vec!["a".to_owned(), "b".to_owned()],
        endpoints: None,
        trigger_reviews: Vec::new(),
        agent_reads: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(r#"jsonb_exists("runs"."review_lineage", 'a') OR jsonb_exists("runs"."review_lineage", 'b')"#),
        "{sql}"
    );
}

#[test]
fn an_endpoint_restriction_narrows_every_run_the_user_sees() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: Vec::new(),
        endpoints: Some(vec!["a".to_owned()]),
        trigger_reviews: Vec::new(),
        agent_reads: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(
            r#"AND ("runs"."endpoint_slug" IN ('a') OR jsonb_exists("runs"."review_lineage", 'a'))"#
        ),
        "{sql}"
    );
}

#[test]
fn a_trigger_review_reaches_only_runs_no_person_started() {
    use sea_orm::QueryTrait;
    let vis = RunVisibility::For {
        user_id: uuid::Uuid::nil(),
        review_slugs: Vec::new(),
        endpoints: None,
        trigger_reviews: vec![("hook".to_owned(), "gh".to_owned())],
        agent_reads: Vec::new(),
    };
    let sql = runs::Entity::find()
        .filter(visibility_cond(&vis))
        .build(DatabaseBackend::Postgres)
        .to_string();
    assert!(
        sql.contains(
            r#"("runs"."owner_id" IS NULL AND "runs"."initiator_user_id" IS NULL AND "runs"."caller_kind" = 'hook' AND "runs"."caller_id" = 'gh')"#
        ),
        "{sql}"
    );
}
