//! A run's inputs (issue #51, m0019): raw SQL over `runs.inputs`. Written once when the job goes
//! to a runner, then each setup step's end lands in `inputs.setup[step].result` as the runner
//! reports it (protocol v4) — or, for the step still running when the lease ended early (a
//! cancel, the watchdog, a lost runner), the server marks it `interrupted`. What is written is
//! already masked (`runtime::run_inputs`); this layer only stores it, and only
//! [`RunStore::get_with_inputs`] reads it back (`GET /api/runs/{id}`, `run.get`).

use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use uuid::Uuid;

use super::run::{RunCall, RunDetail, RunStore, RunVisibility};
use super::state_sql::stmt;
use super::{StoreError, db_err};
use crate::runner::protocol::SetupReport;

/// A step's end as `inputs.setup[step].result` holds it: a commit only when it is a commit id.
fn result_of(r: &SetupReport) -> Value {
    let mut v = json!({
        "exit_code": r.exit_code,
        "timed_out": r.timed_out,
        "duration_ms": r.duration_ms,
    });
    if let Some(c) = r.commit.as_deref().filter(|c| SetupReport::valid_commit(c)) {
        v["commit"] = json!(c);
    }
    v
}

impl RunStore {
    /// [`RunStore::get`] with the run's `inputs` — `GET /api/runs/{id}` and `run.get` only.
    pub async fn get_with_inputs(
        &self,
        visibility: &RunVisibility,
        id: Uuid,
    ) -> Result<Option<(RunDetail, Vec<RunCall>)>, StoreError> {
        self.detail(visibility, id, true).await
    }

    pub async fn set_inputs(&self, id: Uuid, inputs: Value) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE runs SET inputs = $2 WHERE id = $1",
                vec![id.into(), inputs.into()],
            ))
            .await
            .map_err(db_err("run::set_inputs"))?;
        Ok(())
    }

    /// Records how setup step `report.step` ended; a step the inputs do not list is ignored.
    pub async fn record_setup_step(&self, id: Uuid, report: SetupReport) -> Result<(), StoreError> {
        self.record_setup_result(id, report.step, result_of(&report))
            .await
    }

    /// Records that setup step `step` was still running when its run's lease ended early: no
    /// exit code of its own, `interrupted`.
    pub async fn record_setup_interrupted(
        &self,
        id: Uuid,
        step: u32,
        duration_ms: u64,
    ) -> Result<(), StoreError> {
        let result = json!({
            "exit_code": null,
            "timed_out": false,
            "interrupted": true,
            "duration_ms": duration_ms,
        });
        self.record_setup_result(id, step, result).await
    }

    /// The `CASE` guards `jsonb_array_length` (an error on a non-array): Postgres does not
    /// promise to evaluate `AND` left to right.
    async fn record_setup_result(
        &self,
        id: Uuid,
        step: u32,
        result: Value,
    ) -> Result<(), StoreError> {
        self.db
            .execute(stmt(
                "UPDATE runs SET inputs = jsonb_set(inputs, \
                   ARRAY['setup', $2::text, 'result'], $3::jsonb) \
                 WHERE id = $1 AND CASE WHEN jsonb_typeof(inputs->'setup') = 'array' \
                   THEN jsonb_array_length(inputs->'setup') ELSE 0 END > $4",
                vec![
                    id.into(),
                    step.to_string().into(),
                    result.into(),
                    i64::from(step).into(),
                ],
            ))
            .await
            .map_err(db_err("run::record_setup_step"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_commit_id_is_kept() {
        let mut r = SetupReport {
            step: 1,
            exit_code: Some(0),
            timed_out: false,
            duration_ms: 7,
            commit: Some("ab".repeat(20)),
        };
        assert_eq!(result_of(&r)["commit"], json!("ab".repeat(20)));
        r.commit = Some("not a commit; secret".into());
        let v = result_of(&r);
        assert!(v.get("commit").is_none(), "{v}");
        assert_eq!(v["exit_code"], json!(0));
    }
}
