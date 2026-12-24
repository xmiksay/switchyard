//! `endpoints.budgets` JSONB <-> [`Budgets`].

use serde::{Deserialize, Serialize};

use crate::model::Budgets;

use super::StoreError;

#[derive(Serialize, Deserialize, Default)]
struct BudgetsJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_calls: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wall_clock_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_pages: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_concurrency: Option<u32>,
}

pub(super) fn budgets_to_json(budgets: &Budgets) -> serde_json::Value {
    let json = BudgetsJson {
        max_calls: budgets.max_calls,
        max_bytes: budgets.max_bytes,
        wall_clock_ms: budgets.wall_clock.map(|d| d.as_millis() as u64),
        max_pages: budgets.max_pages,
        max_concurrency: budgets.max_concurrency,
    };
    serde_json::to_value(json).expect("BudgetsJson serialization is infallible for this shape")
}

pub(super) fn json_to_budgets(value: &serde_json::Value) -> Result<Budgets, StoreError> {
    let parsed: BudgetsJson = serde_json::from_value(value.clone())
        .map_err(|e| StoreError::Malformed(format!("endpoints.budgets: {e}")))?;
    Ok(Budgets {
        max_calls: parsed.max_calls,
        max_bytes: parsed.max_bytes,
        wall_clock: parsed.wall_clock_ms.map(std::time::Duration::from_millis),
        max_pages: parsed.max_pages,
        max_concurrency: parsed.max_concurrency,
    })
}
