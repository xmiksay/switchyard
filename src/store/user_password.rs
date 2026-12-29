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

/// Runs a full argon2 verify against [`DUMMY_HASH`] on a path that has no account to check, so
/// "no such user" costs what "wrong password" does and the login form's timing does not tell
/// which emails exist. Always `false`.
pub(super) fn dummy_verify(password: &Secret) -> bool {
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
    fn the_dummy_verify_never_matches() {
        assert!(!dummy_verify(&Secret::for_tests(
            "switchyard-dummy-password"
        )));
        assert!(!dummy_verify(&Secret::for_tests("anything else")));
    }
}
