//! Reference helpers shared by the stores that write cross-table references: the scope rules
//! (`authz::scope_rules`) as a store result, and a `RESTRICT`ed delete as a conflict.

use sea_orm::DbErr;

use crate::model::Scope;

use super::{StoreError, db_err};

/// As [`db_err`], but a foreign-key violation (a `RESTRICT` reference: an instance still listed
/// by an endpoint, an authorization still used by an instance) becomes a [`StoreError::Conflict`]
/// naming `what`, so a delete of something in use is a 4xx, not a 500.
pub(crate) fn in_use_err(context: &'static str, what: String) -> impl Fn(DbErr) -> StoreError {
    move |e| {
        // `ON DELETE RESTRICT` is SQLSTATE 23001 (restrict_violation), which `sql_err` does not
        // classify; NO ACTION is 23503.
        let text = e.to_string();
        let restricted = matches!(
            e.sql_err(),
            Some(sea_orm::SqlErr::ForeignKeyConstraintViolation(_))
        ) || text.contains("violates RESTRICT setting");
        if restricted {
            StoreError::Conflict(format!("{what} is still in use"))
        } else {
            db_err(context)(e)
        }
    }
}

/// Resolves a reference from an object in `referrer` to one whose scope is `target` (`None`:
/// no such object). A target in another user's personal scope is [`StoreError::NotFound`], like
/// a missing one; a refused space/personal crossing is a [`StoreError::Conflict`] naming the rule.
pub(crate) fn check_reference(
    kind: crate::authz::scope_rules::Reference,
    referrer: Scope,
    target: Option<Scope>,
) -> Result<Scope, StoreError> {
    use crate::authz::scope_rules::{ScopeRuleError, check};
    let target = target.ok_or(StoreError::NotFound)?;
    match check(kind, referrer, target) {
        Ok(()) => Ok(target),
        Err(ScopeRuleError::ForeignScope { .. }) => Err(StoreError::NotFound),
        Err(e) => Err(StoreError::Conflict(e.to_string())),
    }
}
