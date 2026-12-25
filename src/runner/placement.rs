//! Which runner may take a job (roadmap Fáze 6): pure, tested as a matrix. A runner serves only
//! its own scope — a space runner only space commands, a personal runner only its owner's
//! personal commands (a space command never goes to a personal runner, even when its owner
//! starts it) — and must carry every label of the command's selector.

use std::collections::BTreeSet;

use crate::exec::Placement;
use crate::model::Scope;

pub fn eligible(runner_scope: Scope, runner_labels: &BTreeSet<String>, job: &Placement) -> bool {
    runner_scope == job.scope && job.labels.is_subset(runner_labels)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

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
            assert_eq!(eligible(scope, &labels(l), &j), want, "case {i}");
        }
    }
}
