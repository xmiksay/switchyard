//! A command run's lease on a runner (roadmap Fáze 6, R6/T3): the lease lives on the run's row
//! (`runner_id`, `lease_id`, `lease_expires_at`). `queued → dispatched` when a runner takes it,
//! renewed by the runner's heartbeats, `interrupted` when no heartbeat renewed it in time. Every
//! statement also names the runner, so a stale runner can never touch another's lease.

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use uuid::Uuid;

use super::{RunStore, StoreError, db_err};

impl RunStore {
    /// `queued → dispatched` on `runner_id`'s lease. `false`: the run is no longer queued (it
    /// was cancelled meanwhile). The runner's identity goes into `exec` now: a run the sweep or a
    /// revoke ends never gets a `finish`, and `runner_id` is nulled when the runner is deleted.
    pub async fn lease(
        &self,
        run_id: Uuid,
        runner: (Uuid, &str, Option<&str>),
        lease_id: Uuid,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let (runner_id, runner_name, job) = runner;
        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE runs SET status = 'dispatched', runner_id = $2, lease_id = $3, \
                   lease_expires_at = $4, \
                   exec = COALESCE(exec, '{}'::jsonb) || jsonb_build_object( \
                     'runner', jsonb_strip_nulls(jsonb_build_object( \
                       'id', $2::uuid, 'name', $5::text, 'job', $6::text)), \
                     'lease_id', $3::uuid) \
                 WHERE id = $1 AND status = 'queued'",
                [
                    run_id.into(),
                    runner_id.into(),
                    lease_id.into(),
                    expires_at.into(),
                    runner_name.into(),
                    job.map(str::to_owned).into(),
                ],
            ))
            .await
            .map_err(db_err("run::lease"))?;
        Ok(res.rows_affected() > 0)
    }

    /// A heartbeat: every listed lease of `runner_id` still open lives until `expires_at`.
    pub async fn extend_leases(
        &self,
        runner_id: Uuid,
        leases: &[Uuid],
        expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        if leases.is_empty() {
            return Ok(());
        }
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE runs SET lease_expires_at = $3 \
                 WHERE runner_id = $1 AND lease_id = ANY($2) \
                   AND status IN ('dispatched', 'running')",
                [runner_id.into(), leases.to_vec().into(), expires_at.into()],
            ))
            .await
            .map_err(db_err("run::extend_leases"))?;
        Ok(())
    }

    /// Ends every open lease past its expiry as `interrupted`; returns their lease ids.
    pub async fn expire_leases(&self, now: DateTime<Utc>) -> Result<Vec<Uuid>, StoreError> {
        self.interrupt_leases(
            "lease_expires_at <= $1",
            now.into(),
            "runner_lost",
            "run::expire_leases",
        )
        .await
    }

    /// Ends every open lease of `runner_id` as `interrupted` (it was revoked or deleted).
    pub async fn interrupt_leases_of(&self, runner_id: Uuid) -> Result<Vec<Uuid>, StoreError> {
        self.interrupt_leases(
            "runner_id = $1",
            runner_id.into(),
            "runner_revoked",
            "run::interrupt_leases_of",
        )
        .await
    }

    async fn interrupt_leases(
        &self,
        cond: &str,
        value: sea_orm::Value,
        kind: &str,
        context: &'static str,
    ) -> Result<Vec<Uuid>, StoreError> {
        let sql = format!(
            "UPDATE runs SET status = 'interrupted', finished_at = now(), \
               errors = jsonb_build_object('kind', $2::text, 'message', \
                 'the runner holding the lease went away'), \
               exec = COALESCE(exec, '{{}}'::jsonb) || jsonb_build_object('error_kind', $2::text) \
             WHERE lease_id IS NOT NULL AND status IN ('dispatched', 'running') AND {cond} \
             RETURNING lease_id"
        );
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                &sql,
                [value, kind.into()],
            ))
            .await
            .map_err(db_err(context))?;
        rows.iter()
            .map(|r| r.try_get::<Uuid>("", "lease_id").map_err(db_err(context)))
            .collect()
    }

    /// Appends live output lines (already masked) to a run.
    pub async fn append_events(
        &self,
        run_id: Uuid,
        lines: &[(u32, &str, &str)],
    ) -> Result<(), StoreError> {
        if lines.is_empty() {
            return Ok(());
        }
        let seqs: Vec<i32> = lines.iter().map(|(s, _, _)| *s as i32).collect();
        let streams: Vec<String> = lines.iter().map(|(_, s, _)| (*s).to_owned()).collect();
        let texts: Vec<String> = lines.iter().map(|(_, _, l)| (*l).to_owned()).collect();
        self.db
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO run_events (run_id, seq, stream, line) \
                 SELECT $1, s, st, l FROM unnest($2::int[], $3::text[], $4::text[]) AS x(s, st, l) \
                 ON CONFLICT DO NOTHING",
                [run_id.into(), seqs.into(), streams.into(), texts.into()],
            ))
            .await
            .map_err(db_err("run::append_events"))?;
        Ok(())
    }

    /// A run's output lines after `after_seq`, oldest first (at most `limit`).
    pub async fn events(
        &self,
        run_id: Uuid,
        after_seq: i64,
        limit: u64,
    ) -> Result<Vec<(u32, String, String)>, StoreError> {
        self.events_of(run_id, after_seq, limit, None).await
    }

    /// [`Self::events`] of only the `streams` listed (`None`: all).
    pub async fn events_of(
        &self,
        run_id: Uuid,
        after_seq: i64,
        limit: u64,
        streams: Option<Vec<String>>,
    ) -> Result<Vec<(u32, String, String)>, StoreError> {
        let rows = self
            .db
            .query_all(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT seq, stream, line FROM run_events WHERE run_id = $1 AND seq > $2 \
                   AND ($4::text[] IS NULL OR stream = ANY($4)) \
                 ORDER BY seq LIMIT $3",
                [
                    run_id.into(),
                    after_seq.into(),
                    (limit as i64).into(),
                    streams.into(),
                ],
            ))
            .await
            .map_err(db_err("run::events"))?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get::<i32>("", "seq")
                        .map_err(db_err("run::events"))?
                        .max(0) as u32,
                    r.try_get::<String>("", "stream")
                        .map_err(db_err("run::events"))?,
                    r.try_get::<String>("", "line")
                        .map_err(db_err("run::events"))?,
                ))
            })
            .collect()
    }
}
