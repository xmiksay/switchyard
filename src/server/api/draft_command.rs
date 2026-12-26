//! What a draft run may do with a command (Rozhodnutí 4/O2) — split from `draft_run.rs` to keep
//! it under the line cap. A command is unapproved when it, or any `env_from` instance (its
//! service, authorization or that authorization's app), differs from the approved state: then
//! only an approver or admin author runs it — an editor has the argv preview. A never-approved
//! authorization is never used. An approved, unchanged command runs as its author could run it in
//! production (§4/B1): as an approver/admin, or through an approved endpoint they may call.

use std::collections::BTreeMap;

use crate::authz;
use crate::model::{Access, ObjectKey, ObjectKind, Slug};
use crate::resolve::command::PlannedCommand;
use crate::resolve::draft::{DraftCommand, DraftRefusal};
use crate::resolve::plan::PlannedAuth;
use crate::versioning::ChangeKind;

use super::Caller;
use super::draft_run::{Container, differs};

pub(super) fn classify(
    caller: &Caller,
    changes: &BTreeMap<ObjectKey, ChangeKind>,
    containing: &[Container],
    slug: &Slug,
    command: &PlannedCommand,
) -> DraftCommand {
    let created =
        |kind, slug: &Slug| changes.get(&(kind, slug.clone())) == Some(&ChangeKind::Created);
    let mut unapproved = differs(changes, ObjectKind::Command, slug);
    for instance in command.env_from.values() {
        let auth = instance.auth.authorization();
        let app = match &instance.auth {
            PlannedAuth::App { app, .. } => Some(app),
            _ => None,
        };
        if auth.is_some_and(|a| created(ObjectKind::Authorization, a))
            || app.is_some_and(|a| created(ObjectKind::ExternalApp, a))
        {
            return DraftCommand::Refused(DraftRefusal::UnapprovedAuthorization);
        }
        unapproved |= differs(changes, ObjectKind::Instance, &instance.slug)
            || differs(changes, ObjectKind::Service, &instance.service.slug)
            || auth.is_some_and(|a| differs(changes, ObjectKind::Authorization, a))
            || app.is_some_and(|a| differs(changes, ObjectKind::ExternalApp, a));
    }
    if unapproved {
        return if authz::may_run_unapproved_command(&caller.principal) {
            DraftCommand::Unapproved
        } else {
            DraftCommand::Refused(DraftRefusal::UnapprovedCommand)
        };
    }
    let listed: Vec<(Slug, Access)> = containing
        .iter()
        .filter(|c| c.commands.contains(slug))
        .map(|c| (c.endpoint.clone(), c.ceiling))
        .collect();
    DraftCommand::Approved {
        callable: authz::draft_call(&caller.principal, &listed) == Some(Access::Write),
    }
}
