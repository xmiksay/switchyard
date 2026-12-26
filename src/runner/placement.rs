//! Which runner may take a job (roadmap Fáze 6): pure, tested as a matrix. A runner serves only
//! its own scope — a space runner only space commands, a personal runner only its owner's
//! personal commands (a space command never goes to a personal runner, even when its owner
//! starts it) — and must carry every label of the command's selector. A session's continuation
//! (Fáze 8) is pinned to the runner holding its workspace: no other runner takes it.

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::exec::Placement;
use crate::model::Scope;

pub fn eligible(
    runner_id: Uuid,
    runner_scope: Scope,
    runner_labels: &BTreeSet<String>,
    job: &Placement,
) -> bool {
    runner_scope == job.scope
        && job.labels.is_subset(runner_labels)
        && job.runner.is_none_or(|pinned| pinned == runner_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(l: &[&str]) -> BTreeSet<String> {
        l.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn scope_and_labels_must_match() {
        let (a, b) = (Scope::User(Uuid::new_v4()), Scope::User(Uuid::new_v4()));
        let job = |scope, l: &[&str]| Placement {
            scope,
            labels: labels(l),
            runner: None,
        };
        let cases = [
            (
                Scope::Space,
                &["linux", "gpu"][..],
                job(Scope::Space, &["linux"]),
                true,
            ),
            (Scope::Space, &[][..], job(Scope::Space, &[]), true),
            (
                Scope::Space,
                &["linux"][..],
                job(Scope::Space, &["linux", "gpu"]),
                false,
            ),
            (a, &["linux"][..], job(Scope::Space, &["linux"]), false),
            (Scope::Space, &["linux"][..], job(a, &["linux"]), false),
            (a, &["linux"][..], job(a, &["linux"]), true),
            (b, &["linux"][..], job(a, &["linux"]), false),
        ];
        for (i, (scope, l, j, want)) in cases.into_iter().enumerate() {
            assert_eq!(
                eligible(Uuid::new_v4(), scope, &labels(l), &j),
                want,
                "case {i}"
            );
        }
    }

    #[test]
    fn a_pinned_job_goes_only_to_its_runner() {
        let (here, other) = (Uuid::new_v4(), Uuid::new_v4());
        let job = Placement {
            scope: Scope::Space,
            labels: labels(&["claude"]),
            runner: Some(here),
        };
        let l = labels(&["claude"]);
        assert!(eligible(here, Scope::Space, &l, &job));
        assert!(!eligible(other, Scope::Space, &l, &job));
        assert!(!eligible(here, Scope::Space, &labels(&[]), &job));
    }
}
