//! Runners (roadmap Fáze 6): who runs a command's process. A command names the runners it may
//! run on by labels ([`RunnerSelector`]); a [`Runner`] is a registered daemon of one scope with
//! the labels the server gave it. Pure data: the protocol is `runner::protocol`, matching
//! `runner::placement`.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::Scope;

/// At most this many labels on a runner or a selector.
pub const MAX_LABELS: usize = 32;

/// `[a-z0-9][a-z0-9._-]{0,31}`.
pub fn check_label(label: &str) -> Result<(), String> {
    let mut chars = label.chars();
    let ok = label.len() <= 32
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "label {label:?} must match [a-z0-9][a-z0-9._-]{{0,31}}"
        ))
    }
}

/// Every problem of a label set, as messages (empty: valid).
pub fn check_labels(labels: &BTreeSet<String>) -> Vec<String> {
    let mut errors: Vec<String> = labels.iter().filter_map(|l| check_label(l).err()).collect();
    if labels.len() > MAX_LABELS {
        errors.push(format!("at most {MAX_LABELS} labels"));
    }
    errors
}

/// Where a command may run: any runner of the command's scope carrying every one of these labels
/// (an empty set: any runner of that scope). Mandatory on every command (Rozhodnutí 6/O1). With
/// an `image` it runs in a k8s Job of that image instead, and only there (Rozhodnutí 9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunnerSelector {
    pub labels: BTreeSet<String>,
    pub image: Option<String>,
}

/// The longest image reference accepted.
pub const MAX_IMAGE_BYTES: usize = 512;

/// A container image reference: `[host[:port]/]path[:tag][@algo:hex]`, the path lowercase
/// (the distribution spec's grammar). No allowlist (Rozhodnutí 9): approving the version is the
/// consent to the image; this only keeps garbage out of a Job spec.
pub fn check_image(image: &str) -> Result<(), String> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        let comp = r"[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*";
        let host = r"[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?)*(?::[0-9]+)?";
        let pattern = format!(
            r"^(?:{host}/)?{comp}(?:/{comp})*(?::[A-Za-z0-9_][A-Za-z0-9_.-]{{0,127}})?(?:@[A-Za-z][A-Za-z0-9]*(?:[-_+.][A-Za-z][A-Za-z0-9]*)*:[0-9a-fA-F]{{32,}})?$"
        );
        regex::Regex::new(&pattern).ok()
    });
    let ok = image.len() <= MAX_IMAGE_BYTES && re.as_ref().is_some_and(|re| re.is_match(image));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "image {image:?} is not an image reference ([host/]path[:tag][@sha256:…], at most \
             {MAX_IMAGE_BYTES} bytes)"
        ))
    }
}

/// Every problem of a selector's `image` (empty: valid or none): its format, and no labels
/// beside it — the k8s pool carries none (Rozhodnutí 9).
pub fn check_selector_image(labels: &BTreeSet<String>, image: Option<&str>) -> Vec<String> {
    let Some(image) = image else {
        return Vec::new();
    };
    let mut errors: Vec<String> = check_image(image).err().into_iter().collect();
    if !labels.is_empty() {
        errors.push(
            "runner.labels must be empty with runner.image (the k8s pool has no labels)".into(),
        );
    }
    errors
}

/// A personal definition never runs on the k8s pool (Rozhodnutí 9: k8s is the space's).
pub const PERSONAL_IMAGE: &str =
    "runner.image runs on the space's k8s pool only: a personal definition cannot have one";

/// A registered runner as the API shows it (never its token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    pub id: Uuid,
    pub name: String,
    pub scope: Scope,
    pub labels: BTreeSet<String>,
    /// The first characters of its token, so a human can tell tokens apart.
    pub token_prefix: String,
    pub token_expires_at: Option<DateTime<Utc>>,
    /// A renewed token's expiry while the runner has not acked it (`token_ack` lost): that token
    /// is already valid beside the current one.
    pub pending_token_expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// `{runner_version, hostname, capacity}` of its last `hello`.
    pub last_hello: Option<serde_json::Value>,
    /// The k8s pool's system row (Fáze 9, `kind = k8s`): no token, configured by the environment.
    pub k8s: bool,
}

/// The k8s pool's row's name; no daemon may take it.
pub const K8S_POOL_NAME: &str = "k8s";

impl Runner {
    pub fn usable(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.token_expires_at.is_none_or(|e| e > now)
    }

    /// When the runner can no longer sign in: the later of its token's and a renewed, not yet
    /// acked token's expiry; `None` when its token never expires.
    pub fn token_valid_until(&self) -> Option<DateTime<Utc>> {
        let current = self.token_expires_at?;
        Some(
            self.pending_token_expires_at
                .map_or(current, |p| p.max(current)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_renewal_extends_the_token() {
        let now = Utc::now();
        let later = now + chrono::Duration::days(30);
        let runner = |current, pending| Runner {
            id: Uuid::nil(),
            name: "r".into(),
            scope: crate::model::Scope::Space,
            labels: BTreeSet::new(),
            token_prefix: String::new(),
            token_expires_at: current,
            pending_token_expires_at: pending,
            revoked_at: None,
            created_at: now,
            last_seen_at: None,
            last_hello: None,
            k8s: false,
        };
        assert_eq!(runner(Some(now), None).token_valid_until(), Some(now));
        assert_eq!(
            runner(Some(now), Some(later)).token_valid_until(),
            Some(later)
        );
        assert_eq!(
            runner(Some(later), Some(now)).token_valid_until(),
            Some(later)
        );
        assert_eq!(runner(None, Some(later)).token_valid_until(), None);
    }

    #[test]
    fn images_are_checked() {
        for ok in [
            "busybox",
            "busybox:1.36",
            "library/busybox:1.36",
            "ghcr.io/xmiksay/switchyard-runner:0.2.0",
            "localhost:5000/a/b_c:dev",
            "registry.example.com/team/agents@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "repo:tag@sha256:0123456789abcdef0123456789abcdef",
        ] {
            assert!(check_image(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "Busybox",
            "a b",
            "repo/../x",
            "-x",
            "/x",
            "x:",
            "x@sha256:12",
            "x;rm",
            &format!("a/{}", "b".repeat(600)),
        ] {
            assert!(check_image(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_image_takes_no_labels() {
        let none = BTreeSet::new();
        let some: BTreeSet<String> = ["gpu".to_owned()].into();
        assert!(check_selector_image(&some, None).is_empty());
        assert!(check_selector_image(&none, Some("busybox")).is_empty());
        assert_eq!(check_selector_image(&some, Some("busybox")).len(), 1);
        assert_eq!(check_selector_image(&none, Some("Bad")).len(), 1);
    }

    #[test]
    fn labels_are_checked() {
        for ok in ["a", "linux", "x86_64", "gpu.big", "0-9", &"a".repeat(32)] {
            assert!(check_label(ok).is_ok(), "{ok}");
        }
        for bad in ["", "A", "-a", ".a", "a b", "á", &"a".repeat(33)] {
            assert!(check_label(bad).is_err(), "{bad}");
        }
        let many: BTreeSet<String> = (0..33).map(|i| format!("l{i}")).collect();
        assert_eq!(check_labels(&many).len(), 1);
    }
}
