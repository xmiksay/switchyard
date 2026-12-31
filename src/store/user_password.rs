//! Local password hashing for [`super::user::UserStore`] — argon2id with the crate's default
//! parameters (a human-chosen password needs a slow KDF), split out of `user.rs` for the line
//! cap together with the dummy verify that keeps `verify_password`'s timing uniform (#73).

use std::sync::LazyLock;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

use crate::secret::Secret;

use super::StoreError;

/// A hash of a throwaway value, made once with the same parameters as every real hash, for
/// [`dummy_verify`]. `None` only if hashing itself failed — then a miss runs no argon2 (and is
/// faster) rather than the process panicking on a login path.
static DUMMY_HASH: LazyLock<Option<String>> = LazyLock::new(|| {
    Argon2::default()
        .hash_password(b"switchyard-dummy-password")
        .map(|h| h.to_string())
        .inspect_err(|e| tracing::warn!("cannot hash the dummy password: {e}"))
        .ok()
});

pub(super) fn hash_password(password: &Secret) -> Result<String, StoreError> {
    Argon2::default()
        .hash_password(password.expose_for_hashing())
        .map(|h| h.to_string())
        .map_err(|e| StoreError::Internal(format!("hashing password: {e}")))
}

/// Whether `password` matches the stored PHC string.
pub(super) fn verify_stored(stored_hash: &str, password: &Secret) -> Result<bool, StoreError> {
    let parsed = PasswordHash::new(stored_hash)
        .map_err(|e| StoreError::Internal(format!("stored password hash is unparsable: {e}")))?;
    Ok(Argon2::default()
        .verify_password(password.expose_for_hashing(), &parsed)
        .is_ok())
}

/// Computes [`DUMMY_HASH`] now — at startup with password login on — so the first miss does not
/// also pay for hashing it.
pub fn warm_password_dummy() {
    LazyLock::force(&DUMMY_HASH);
}

/// The one decision `UserStore::verify_password` makes: whether `password` matches `stored`, the
/// account's hash — `None` when there is no such password account, which still costs a full
/// verify ([`dummy_verify`]) so the timing does not tell which emails exist.
pub(super) fn check_password(stored: Option<&str>, password: &Secret) -> Result<bool, StoreError> {
    match stored {
        Some(hash) => verify_stored(hash, password),
        None => Ok(dummy_verify(password)),
    }
}

/// At most this many argon2 verifies run at once. Each takes ~19 MiB and tens of milliseconds of
/// CPU, so a burst of logins must queue here rather than fill Tokio's blocking pool (up to 512
/// threads) with them (#76).
const MAX_CONCURRENT_VERIFIES: usize = 4;

static VERIFY_SLOTS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAX_CONCURRENT_VERIFIES);

/// [`check_password`] on a blocking thread: argon2 takes tens of milliseconds of CPU, which must
/// not stall a Tokio worker (#76). A slot of [`VERIFY_SLOTS`] is held until the verify ends — the
/// permit moves into the closure, so a caller that gives up waiting does not free it early.
/// Owned arguments, since the closure outlives the borrow.
pub(super) async fn check_password_blocking(
    stored: Option<String>,
    password: Secret,
) -> Result<bool, StoreError> {
    let permit = VERIFY_SLOTS
        .acquire()
        .await
        .map_err(|e| StoreError::Internal(format!("password verification slots closed: {e}")))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check_password(stored.as_deref(), &password)
    })
    .await
    .map_err(|e| StoreError::Internal(format!("password verification task failed: {e}")))?
}

/// How many times [`dummy_verify`] ran per password — the proof a miss goes through it. Keyed by
/// the password, not per thread: the verify runs on a blocking thread, and tests run in parallel.
#[cfg(test)]
static DUMMY_RUNS: std::sync::Mutex<std::collections::BTreeMap<Vec<u8>, u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// [`DUMMY_RUNS`] of `password` (`user_tests` checks `verify_password`'s misses).
#[cfg(test)]
pub(super) fn dummy_runs(password: &Secret) -> u32 {
    let runs = DUMMY_RUNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    runs.get(password.expose_for_hashing())
        .copied()
        .unwrap_or(0)
}

/// Runs a full argon2 verify against [`DUMMY_HASH`] on a path that has no account to check, so
/// "no such user" costs what "wrong password" does. Always `false`.
fn dummy_verify(password: &Secret) -> bool {
    #[cfg(test)]
    {
        let mut runs = DUMMY_RUNS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *runs
            .entry(password.expose_for_hashing().to_vec())
            .or_default() += 1;
    }
    if let Some(hash) = DUMMY_HASH.as_deref() {
        // The value is a hash this process made, so it parses; the result is discarded either
        // way — only the work matters.
        let _ = verify_stored(hash, password);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify_roundtrip() {
        let hash = hash_password(&Secret::for_tests("correct horse battery staple")).unwrap();
        assert!(verify_stored(&hash, &Secret::for_tests("correct horse battery staple")).unwrap());
        assert!(!verify_stored(&hash, &Secret::for_tests("wrong password")).unwrap());
    }

    #[test]
    fn the_dummy_hash_is_a_real_argon2id_hash_with_the_default_parameters() {
        let dummy = DUMMY_HASH.as_deref().expect("the dummy hash is computed");
        let real = hash_password(&Secret::for_tests("anything")).unwrap();
        let (dummy, real) = (
            PasswordHash::new(dummy).unwrap(),
            PasswordHash::new(&real).unwrap(),
        );
        assert_eq!(dummy.algorithm, real.algorithm);
        assert_eq!(dummy.version, real.version);
        assert_eq!(dummy.params.to_string(), real.params.to_string());
    }

    #[test]
    fn a_miss_runs_the_dummy_verify_and_a_hit_does_not() {
        let (right, wrong) = (
            Secret::for_tests("user_password-right"),
            Secret::for_tests("user_password-wrong"),
        );
        let before = dummy_runs(&right);
        assert!(!check_password(None, &right).unwrap());
        assert_eq!(
            dummy_runs(&right),
            before + 1,
            "a miss must run the dummy verify"
        );

        let hash = hash_password(&right).unwrap();
        let wrong_before = dummy_runs(&wrong);
        assert!(check_password(Some(&hash), &right).unwrap());
        assert!(!check_password(Some(&hash), &wrong).unwrap());
        assert_eq!(
            (dummy_runs(&right), dummy_runs(&wrong)),
            (before + 1, wrong_before),
            "a real account verifies its own hash only"
        );
    }

    #[tokio::test]
    async fn the_blocking_check_answers_like_the_direct_one() {
        let hash = hash_password(&Secret::for_tests("right")).unwrap();
        let check = |stored: Option<&str>, pw: &str| {
            check_password_blocking(stored.map(str::to_owned), Secret::for_tests(pw))
        };
        assert!(check(Some(&hash), "right").await.unwrap());
        assert!(!check(Some(&hash), "wrong").await.unwrap());
        assert!(!check(None, "right").await.unwrap());
    }

    #[tokio::test]
    async fn a_verify_waits_for_a_free_slot() {
        let held = VERIFY_SLOTS
            .acquire_many(MAX_CONCURRENT_VERIFIES as u32)
            .await
            .unwrap();
        let check = tokio::spawn(check_password_blocking(None, Secret::for_tests("slots")));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!check.is_finished(), "no slot is free, so no verify runs");
        drop(held);
        assert!(!check.await.unwrap().unwrap());
    }

    #[test]
    fn the_dummy_verify_never_matches() {
        assert!(!dummy_verify(&Secret::for_tests(
            "switchyard-dummy-password"
        )));
        assert!(!dummy_verify(&Secret::for_tests("anything else")));
    }
}
