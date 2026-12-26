//! Which runner may take a job (roadmap Fáze 6): pure, tested as a matrix. A runner serves only
//! its own scope — a space runner only space commands, a personal runner only its owner's
//! personal commands (a space command never goes to a personal runner, even when its owner
//! starts it) — and must carry every label of the command's selector. A session's continuation
//! (Fáze 8) is pinned to the runner holding its workspace: no other runner takes it. A job with
//! an image runs on the k8s pool only, and the pool takes nothing else (Rozhodnutí 9).

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::exec::Placement;
use crate::model::Scope;

pub fn eligible(
    runner_id: Uuid,
    runner_scope: Scope,
    runner_labels: &BTreeSet<String>,
    k8s: bool,
    job: &Placement,
) -> bool {
    job.image.is_some() == k8s
        && runner_scope == job.scope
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
            image: None,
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
                eligible(Uuid::new_v4(), scope, &labels(l), false, &j),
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
            image: None,
        };
        let l = labels(&["claude"]);
        assert!(eligible(here, Scope::Space, &l, false, &job));
        assert!(!eligible(other, Scope::Space, &l, false, &job));
        assert!(!eligible(here, Scope::Space, &labels(&[]), false, &job));
    }

    #[test]
    fn an_image_job_goes_to_the_k8s_pool_only() {
        let pool = Uuid::new_v4();
        let none = labels(&[]);
        let job = |image: Option<&str>, scope, runner| Placement {
            scope,
            labels: BTreeSet::new(),
            runner,
            image: image.map(str::to_owned),
        };
        let user = Scope::User(Uuid::new_v4());
        // (k8s runner, image, scope, pin) → eligible
        let cases = [
            (true, Some("busybox"), Scope::Space, None, true),
            (false, Some("busybox"), Scope::Space, None, false),
            (true, None, Scope::Space, None, false),
            (false, None, Scope::Space, None, true),
            (true, Some("busybox"), user, None, false),
            (true, Some("busybox"), Scope::Space, Some(pool), true),
            (
                true,
                Some("busybox"),
                Scope::Space,
                Some(Uuid::new_v4()),
                false,
            ),
        ];
        for (i, (k8s, image, scope, pin, want)) in cases.into_iter().enumerate() {
            assert_eq!(
                eligible(pool, Scope::Space, &none, k8s, &job(image, scope, pin)),
                want,
                "case {i}"
            );
        }
    }
}
