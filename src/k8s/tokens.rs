//! One-shot job tokens (roadmap Fáze 9, Rozhodnutí 9): `sy_job_` + 32 random bytes, minted per
//! lease by its launcher and handed to the pod through the Job's Secret. Only in memory, and only
//! its sha256: a restart ends every runner run anyway (R6/O2) and reconcile deletes the Jobs.
//!
//! A token is good for its one lease until its deadline (`SY_K8S_START_TIMEOUT_SECS`) and is
//! **spent by the first `hello`** ([`JobTokens::claim`], atomic): that session takes the lease's
//! frame, the channel of what the launcher forwards to the pod (`cancel`, `input`) and the
//! `alive` sender whose drop tells the launcher the pod's session is over. A second use of the
//! token finds nothing.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::runner::hub::ConnMsg;
use crate::runner::protocol::ServerFrame;

/// Every job token starts with this.
pub const JOB_TOKEN_PREFIX: &str = "sy_job_";

/// What the session that spent a token takes over.
pub struct Claim {
    pub lease: Uuid,
    /// The `lease` frame, sent right after `welcome`.
    pub frame: ServerFrame,
    /// What the launcher forwards to the pod.
    pub rx: mpsc::UnboundedReceiver<ConnMsg>,
    /// Held for the session's life.
    pub alive: oneshot::Sender<()>,
}

/// What the launcher hands the session at claim time.
pub struct Handover {
    pub frame: ServerFrame,
    pub rx: mpsc::UnboundedReceiver<ConnMsg>,
    pub alive: oneshot::Sender<()>,
}

struct Slot {
    lease: Uuid,
    deadline: Instant,
    /// `None` once claimed.
    handover: Option<Handover>,
}

#[derive(Default)]
pub struct JobTokens {
    slots: Mutex<BTreeMap<String, Slot>>,
}

fn hash(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A fresh token (never stored).
pub fn mint() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!(
        "{JOB_TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

impl JobTokens {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Slot>> {
        // A poisoned lock only means a panic elsewhere; the map is still consistent.
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Makes `token` good for `lease` until `deadline`.
    pub fn insert(&self, token: &str, lease: Uuid, deadline: Instant, handover: Handover) {
        self.lock().insert(
            hash(token),
            Slot {
                lease,
                deadline,
                handover: Some(handover),
            },
        );
    }

    /// The lease `token` is good for, without spending it (the check before the upgrade).
    pub fn peek(&self, token: &str) -> Option<Uuid> {
        let slots = self.lock();
        let slot = slots.get(&hash(token))?;
        (slot.handover.is_some() && Instant::now() < slot.deadline).then_some(slot.lease)
    }

    /// Spends `token`: the first caller gets the lease's [`Claim`], every later one `None`.
    pub fn claim(&self, token: &str) -> Option<Claim> {
        let mut slots = self.lock();
        let slot = slots.get_mut(&hash(token))?;
        if Instant::now() >= slot.deadline {
            return None;
        }
        let h = slot.handover.take()?;
        Some(Claim {
            lease: slot.lease,
            frame: h.frame,
            rx: h.rx,
            alive: h.alive,
        })
    }

    /// Whether `lease`'s token was spent.
    pub fn claimed(&self, lease: Uuid) -> bool {
        self.lock()
            .values()
            .any(|s| s.lease == lease && s.handover.is_none())
    }

    /// Takes `lease`'s token back unless a pod already spent it, in one step with [`Self::claim`]:
    /// `true` when a pod holds the lease (it must not be failed), `false` when none can claim it
    /// any more.
    pub fn withdraw(&self, lease: Uuid) -> bool {
        let mut spent = false;
        for slot in self.lock().values_mut().filter(|s| s.lease == lease) {
            spent |= slot.handover.take().is_none();
        }
        spent
    }

    /// Forgets `lease`'s token (its job is over).
    pub fn remove(&self, lease: Uuid) {
        self.lock().retain(|_, s| s.lease != lease);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn handover() -> (Handover, oneshot::Receiver<()>) {
        let (_tx, rx) = mpsc::unbounded_channel();
        let (alive, gone) = oneshot::channel();
        let frame = ServerFrame::Cancel { lease: Uuid::nil() };
        (Handover { frame, rx, alive }, gone)
    }

    #[test]
    fn a_token_is_spent_once_and_only_for_its_lease() {
        let tokens = JobTokens::default();
        let (lease, other) = (Uuid::new_v4(), Uuid::new_v4());
        let token = mint();
        assert!(token.starts_with(JOB_TOKEN_PREFIX) && token.len() > 40);
        assert_ne!(token, mint());
        let (h, mut gone) = handover();
        tokens.insert(&token, lease, Instant::now() + Duration::from_secs(60), h);
        assert_eq!(tokens.peek(&token), Some(lease));
        assert_eq!(tokens.peek("sy_job_other"), None);
        assert!(!tokens.claimed(lease));
        let claim = tokens.claim(&token).expect("the first claim");
        assert_eq!(claim.lease, lease);
        assert!(tokens.claimed(lease));
        assert!(!tokens.claimed(other));
        assert!(tokens.claim(&token).is_none(), "spent");
        assert_eq!(tokens.peek(&token), None);
        drop(claim);
        assert!(gone.try_recv().is_err(), "the session's end is seen");
        tokens.remove(lease);
        assert!(!tokens.claimed(lease));
    }

    #[test]
    fn an_expired_token_is_refused() {
        let tokens = JobTokens::default();
        let token = mint();
        let (h, _gone) = handover();
        tokens.insert(&token, Uuid::new_v4(), Instant::now(), h);
        assert_eq!(tokens.peek(&token), None);
        assert!(tokens.claim(&token).is_none());
    }

    #[test]
    fn a_withdrawn_token_cannot_be_claimed_and_a_spent_one_is_reported() {
        let tokens = JobTokens::default();
        let later = Instant::now() + Duration::from_secs(60);
        let (unspent, spent) = (Uuid::new_v4(), Uuid::new_v4());
        let (a, b) = (mint(), mint());
        tokens.insert(&a, unspent, later, handover().0);
        tokens.insert(&b, spent, later, handover().0);
        let _claim = tokens.claim(&b).expect("the pod connected");
        assert!(!tokens.withdraw(unspent), "nobody held it");
        assert!(tokens.claim(&a).is_none(), "and nobody can now");
        assert!(
            tokens.withdraw(spent),
            "a pod holds it: do not fail the lease"
        );
    }
}
