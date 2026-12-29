//! A run's inputs (issue #51, m0019): raw SQL over `runs.inputs`. Written once when the job goes
//! to a runner, then each setup step's end lands in `inputs.setup[step].result` as the runner
//! reports it (protocol v4). What is written is already masked (`runtime::run_inputs`); this
//! layer only stores and reads it.

use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use uuid::Uuid;

use super::run::RunStore;
use super::{StoreError, db_err};
use crate::runner::protocol::SetupReport;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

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
        self.db
            .execute(stmt(
                "UPDATE runs SET inputs = jsonb_set(inputs, \
                   ARRAY['setup', $2::text, 'result'], $3::jsonb) \
                 WHERE id = $1 AND jsonb_typeof(inputs->'setup') = 'array' \
                   AND jsonb_array_length(inputs->'setup') > $4",
                vec![
                    id.into(),
                    report.step.to_string().into(),
                    result_of(&report).into(),
                    i64::from(report.step).into(),
                ],
            ))
            .await
            .map_err(db_err("run::record_setup_step"))?;
        Ok(())
    }

    /// The run's inputs. The caller checked the run is visible (`RunStore::get`).
    pub async fn inputs_of(&self, id: Uuid) -> Result<Option<Value>, StoreError> {
        let ctx = "run::inputs_of";
        let row = self
            .db
            .query_one(stmt(
                "SELECT inputs FROM runs WHERE id = $1",
                vec![id.into()],
            ))
            .await
            .map_err(db_err(ctx))?;
        match row {
            Some(r) => r.try_get("", "inputs").map_err(db_err(ctx)),
            None => Ok(None),
        }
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
