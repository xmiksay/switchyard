//! The broken triggers the Errors section lists (#67, #88): every enabled space hook and
//! schedule with stored `problems`, in one query for both kinds — not a row-to-model round trip
//! per trigger (`HookStore::all` resolves each one's target).

use sea_orm::{DatabaseBackend, FromQueryResult, Statement};
use serde_json::Value;

use crate::model::{Slug, TriggerKind};

use super::error_events::ErrorEventStore;
use super::hook::problems_of;
use super::{StoreError, db_err, parse_slug};

/// An enabled trigger whose stored `problems` refuse every delivery or firing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenTrigger {
    pub kind: TriggerKind,
    pub slug: Slug,
    pub problems: Vec<String>,
}

#[derive(FromQueryResult)]
struct Row {
    hook: bool,
    slug: String,
    problems: Value,
}

/// A disabled trigger never fires (a plugin installs its hooks disabled), so its problems are
/// not an error yet.
const SQL: &str = "SELECT true AS hook, slug, problems FROM hooks \
      WHERE enabled AND problems <> '[]'::jsonb \
    UNION ALL SELECT false, slug, problems FROM schedules \
      WHERE enabled AND problems <> '[]'::jsonb \
    ORDER BY hook DESC, slug";

impl ErrorEventStore {
    pub async fn broken_triggers(&self) -> Result<Vec<BrokenTrigger>, StoreError> {
        let rows = Row::find_by_statement(Statement::from_string(DatabaseBackend::Postgres, SQL))
            .all(&self.db)
            .await
            .map_err(db_err("error_events::broken_triggers"))?;
        rows.into_iter()
            .map(|r| {
                Ok(BrokenTrigger {
                    kind: if r.hook {
                        TriggerKind::Hook
                    } else {
                        TriggerKind::Schedule
                    },
                    slug: parse_slug(&r.slug)?,
                    problems: problems_of(&r.problems)?,
                })
            })
            .collect()
    }
}
