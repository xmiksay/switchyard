//! The crypto seam (design §11, *Vyměnitelné vrstvy*): every sealed column goes through a
//! [`SecretBackend`]. Today the only implementation is the local [`Keyring`] (AES-256-GCM,
//! `SY_SECRET_KEYS`). An optional Vault/OpenBao Transit backend is a later, separate component;
//! the sealed values stay in Postgres either way.
//!
//! # Compatibility of the stored shape
//!
//! [`Sealed`] `{kid, nonce, ct}` does not change for another backend; the `kid` namespace keeps
//! them apart. A local key id is `[A-Za-z0-9_-]+` ([`Keyring::parse`] enforces it), so a key id
//! containing `:` can never be local. A Transit backend would use `vault:<key>:v<N>`, an empty
//! `nonce` (Transit carries its nonce inside the ciphertext) and its ciphertext as `ct`. Because
//! the namespaces are disjoint, a composite backend can open both and `switchyard secrets rotate`
//! can rewrap local → Transit without a format migration.

use std::fmt;

use async_trait::async_trait;

use super::{Aad, CryptoError, Keyring, Sealed, Secret};

/// Seals and opens secret column values. Async because a remote backend (Transit) is a network
/// call; the local keyring simply never awaits.
#[async_trait]
pub trait SecretBackend: Send + Sync + fmt::Debug {
    async fn seal(&self, aad: &Aad<'_>, secret: &Secret) -> Result<Sealed, CryptoError>;

    async fn open(&self, aad: &Aad<'_>, sealed: &Sealed) -> Result<Secret, CryptoError>;

    /// Is `sealed` under the key new values are sealed with? `secrets rotate` rewraps
    /// everything for which this is `false`.
    fn is_current(&self, sealed: &Sealed) -> bool;

    /// The key id new values are sealed with — what `secrets status` reports as active, and the
    /// SQL prefilter `rotate` uses.
    fn active_kid(&self) -> String;

    /// Re-seals under the active key. The default opens and seals again; a Transit backend
    /// overrides it with `transit/rewrap`, so the server never sees the plaintext.
    async fn rewrap(&self, aad: &Aad<'_>, sealed: &Sealed) -> Result<Sealed, CryptoError> {
        let secret = self.open(aad, sealed).await?;
        self.seal(aad, &secret).await
    }
}

#[async_trait]
impl SecretBackend for Keyring {
    async fn seal(&self, aad: &Aad<'_>, secret: &Secret) -> Result<Sealed, CryptoError> {
        Keyring::seal(self, aad, secret)
    }

    async fn open(&self, aad: &Aad<'_>, sealed: &Sealed) -> Result<Secret, CryptoError> {
        Keyring::open(self, aad, sealed)
    }

    fn is_current(&self, sealed: &Sealed) -> bool {
        sealed.kid == Keyring::active_kid(self)
    }

    fn active_kid(&self) -> String {
        Keyring::active_kid(self).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;
    use uuid::Uuid;

    use super::*;

    fn aad(row_id: Uuid) -> Aad<'static> {
        Aad {
            table: "authorizations",
            column: "credential",
            row_id,
        }
    }

    fn ring(spec: &[(&str, u8)]) -> Arc<dyn SecretBackend> {
        let spec: Vec<String> = spec
            .iter()
            .map(|(kid, byte)| format!("{kid}:{}", B64.encode([*byte; 32])))
            .collect();
        Arc::new(Keyring::parse(&spec.join(",")).expect("valid keys"))
    }

    fn reveal(secret: &Secret) -> String {
        secret.expose_for_token_request().to_owned()
    }

    #[tokio::test]
    async fn roundtrips_through_the_trait_object() {
        let backend = ring(&[("k1", 1)]);
        let row = Uuid::new_v4();
        let sealed = backend
            .seal(&aad(row), &Secret::from_raw("tok".into()))
            .await
            .unwrap();
        assert_eq!(
            reveal(&backend.open(&aad(row), &sealed).await.unwrap()),
            "tok"
        );
    }

    #[tokio::test]
    async fn another_row_does_not_open() {
        let backend = ring(&[("k1", 1)]);
        let sealed = backend
            .seal(&aad(Uuid::new_v4()), &Secret::from_raw("tok".into()))
            .await
            .unwrap();
        assert_eq!(
            backend
                .open(&aad(Uuid::new_v4()), &sealed)
                .await
                .unwrap_err(),
            CryptoError::Decrypt
        );
    }

    #[tokio::test]
    async fn unknown_kid_is_reported() {
        let old = ring(&[("k1", 1)]);
        let new = ring(&[("k2", 2)]);
        let row = Uuid::new_v4();
        let sealed = old
            .seal(&aad(row), &Secret::from_raw("tok".into()))
            .await
            .unwrap();
        assert_eq!(
            new.open(&aad(row), &sealed).await.unwrap_err(),
            CryptoError::UnknownKid("k1".into())
        );
    }

    #[tokio::test]
    async fn rewrap_moves_a_value_to_the_active_key() {
        let old = ring(&[("k1", 1)]);
        let both = ring(&[("k2", 2), ("k1", 1)]);
        let only_new = ring(&[("k2", 2)]);
        let row = Uuid::new_v4();
        let sealed = old
            .seal(&aad(row), &Secret::from_raw("tok".into()))
            .await
            .unwrap();
        assert!(!both.is_current(&sealed));
        assert_eq!(both.active_kid(), "k2");

        let rewrapped = both.rewrap(&aad(row), &sealed).await.unwrap();
        assert_eq!(rewrapped.kid, "k2");
        assert!(both.is_current(&rewrapped));
        assert_eq!(
            reveal(&only_new.open(&aad(row), &rewrapped).await.unwrap()),
            "tok"
        );
    }

    #[test]
    fn a_vault_style_kid_can_never_be_a_local_one() {
        let spec = format!("vault:k:v1:{}", B64.encode([1u8; 32]));
        assert!(Keyring::parse(&spec).is_err());
    }
}
