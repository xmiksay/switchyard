//! The run log's page (issue #64): `GET /api/runs` and MCP `run.list`. Filter, order, offset,
//! limit and the total all happen in SQL, under one `WHERE` — the caller's run visibility
//! included, so the total never counts a run the caller cannot read.

use sea_orm::{
    ColumnTrait, Condition, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    Select,
};

use crate::entity::runs;

use super::run::visibility_cond;
use super::run_codec::{outcome_to_str, state_to_str};
use super::run_rows::summary_to_model;
use super::{RunFilter, RunStore, RunSummary, RunVisibility, StoreError, db_err, in_scope};

fn filtered(visibility: &RunVisibility, filter: &RunFilter) -> Select<runs::Entity> {
    let mut cond = Condition::all().add(visibility_cond(visibility));
    if let Some(scope) = filter.scope {
        cond = cond.add(in_scope(runs::Column::OwnerId, scope));
    }
    if !filter.endpoint_slugs.is_empty() {
        cond = cond.add(
            runs::Column::EndpointSlug.is_in(filter.endpoint_slugs.iter().map(|s| s.as_str())),
        );
    }
    if !filter.statuses.is_empty() {
        cond =
            cond.add(runs::Column::Status.is_in(filter.statuses.iter().map(|s| state_to_str(*s))));
    }
    if !filter.outcomes.is_empty() {
        cond = cond
            .add(runs::Column::Outcome.is_in(filter.outcomes.iter().map(|o| outcome_to_str(*o))));
    }
    runs::Entity::find().filter(cond)
}

impl RunStore {
    /// One page of the runs `visibility` reads that `filter` keeps, newest first unless
    /// `oldest_first`.
    pub async fn list(
        &self,
        visibility: &RunVisibility,
        filter: &RunFilter,
    ) -> Result<Vec<RunSummary>, StoreError> {
        let query = filtered(visibility, filter);
        let query = if filter.oldest_first {
            query
                .order_by_asc(runs::Column::CreatedAt)
                .order_by_asc(runs::Column::Id)
        } else {
            query
                .order_by_desc(runs::Column::CreatedAt)
                .order_by_desc(runs::Column::Id)
        };
        let rows = query
            .limit(filter.limit)
            .offset(filter.offset)
            .into_partial_model()
            .all(&self.db)
            .await
            .map_err(db_err("run::list"))?;
        rows.into_iter().map(summary_to_model).collect()
    }

    /// How many runs [`Self::list`] pages through: the same `WHERE`, no limit.
    pub async fn count(
        &self,
        visibility: &RunVisibility,
        filter: &RunFilter,
    ) -> Result<u64, StoreError> {
        filtered(visibility, filter)
            .count(&self.db)
            .await
            .map_err(db_err("run::count"))
    }
}
