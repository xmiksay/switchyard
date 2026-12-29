//! At-rest encryption for every secret column (identity §8): AES-256-GCM, keys from
//! `SY_SECRET_KEYS` (`kid:base64(32 bytes),…`, the first one active), each value stored as
//! [`Sealed`] `{kid, nonce, ct}`.
//!
//! The AAD is `(table, column, row id)` ([`Aad`]), so a ciphertext copied into another row or
//! column fails to open instead of silently becoming that row's secret. Older keys stay in the
//! list only to open what they sealed; `seal` always uses the first.
//!
//! [`Keyring::seal`] is the only way a [`Secret`] reaches the database — there is no plaintext
//! read-back for storage any more.

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::Secret;

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

/// The encryption keys, first one active. `Debug` prints only the key ids.
#[derive(Clone)]
pub struct Keyring {
    keys: Vec<(String, Zeroizing<[u8; KEY_LEN]>)>,
}

impl fmt::Debug for Keyring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kids: Vec<&str> = self.keys.iter().map(|(kid, _)| kid.as_str()).collect();
        f.debug_struct("Keyring").field("kids", &kids).finish()
    }
}

/// Which cell a sealed value belongs to. Binding all three into the AAD is what stops a
/// ciphertext moving between rows, columns or tables.
#[derive(Debug, Clone, Copy)]
pub struct Aad<'a> {
    pub table: &'a str,
    pub column: &'a str,
    pub row_id: Uuid,
}

impl Aad<'_> {
    fn bytes(&self) -> Vec<u8> {
        format!("{}\0{}\0{}", self.table, self.column, self.row_id).into_bytes()
    }
}

/// The stored shape of an encrypted value (a JSONB column).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub kid: String,
    /// base64, 96 bits.
    pub nonce: String,
    /// base64 ciphertext including the GCM tag.
    pub ct: String,
}

/// Names the offending entry by its 0-based position only, never by any text from it: with
/// kid and key swapped (`<base64key>:k1`) the "key id" is the master key itself, and an
/// unpadded key can even pass the key-id check — so not even a valid-looking kid is echoed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyringError {
    #[error("SY_SECRET_KEYS is empty")]
    Empty,
    #[error("SY_SECRET_KEYS entry {0} is not `kid:base64key`")]
    Malformed(usize),
    #[error(
        "SY_SECRET_KEYS entry {0}: the key id must be non-empty [A-Za-z0-9_-] \
         (are the key id and the key swapped?)"
    )]
    BadKid(usize),
    #[error("SY_SECRET_KEYS entry {0}: the key is not base64 of exactly 32 bytes")]
    BadKey(usize),
    #[error("SY_SECRET_KEYS entry {0} repeats an earlier key id")]
    DuplicateKid(usize),
}

/// Never carries plaintext or key material — only what went wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("sealed with unknown key id {0:?}")]
    UnknownKid(String),
    #[error("sealed value is malformed")]
    Malformed,
    #[error("decryption failed (wrong key, wrong row, or tampered ciphertext)")]
    Decrypt,
    #[error("encryption failed")]
    Encrypt,
}

impl Keyring {
    /// Parses `SY_SECRET_KEYS`: comma-separated `kid:base64key`, the first one active.
    pub fn parse(spec: &str) -> Result<Self, KeyringError> {
        let mut keys: Vec<(String, Zeroizing<[u8; KEY_LEN]>)> = Vec::new();
        for (i, entry) in spec.split(',').map(str::trim).enumerate() {
            if entry.is_empty() {
                continue;
            }
            let (kid, b64) = entry.split_once(':').ok_or(KeyringError::Malformed(i))?;
            let kid = kid.trim();
            let valid_kid = !kid.is_empty()
                && kid
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !valid_kid {
                return Err(KeyringError::BadKid(i));
            }
            if keys.iter().any(|(k, _)| k == kid) {
                return Err(KeyringError::DuplicateKid(i));
            }
            let raw = Zeroizing::new(
                B64.decode(b64.trim())
                    .map_err(|_| KeyringError::BadKey(i))?,
            );
            let key: [u8; KEY_LEN] = raw
                .as_slice()
                .try_into()
                .map_err(|_| KeyringError::BadKey(i))?;
            keys.push((kid.to_owned(), Zeroizing::new(key)));
        }
        if keys.is_empty() {
            return Err(KeyringError::Empty);
        }
        Ok(Self { keys })
    }

    /// A fixed, publicly known key. Only for tests — anything it seals is effectively plaintext.
    #[doc(hidden)]
    pub fn for_tests() -> Self {
        Self {
            keys: vec![("test".to_owned(), Zeroizing::new([7u8; KEY_LEN]))],
        }
    }

    /// The id new values are sealed with.
    pub fn active_kid(&self) -> &str {
        // `parse` and `for_tests` both guarantee at least one key.
        self.keys.first().map(|(kid, _)| kid.as_str()).unwrap_or("")
    }

    pub fn seal(&self, aad: &Aad<'_>, secret: &Secret) -> Result<Sealed, CryptoError> {
        let (kid, key) = self.keys.first().ok_or(CryptoError::Encrypt)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| CryptoError::Encrypt)?;
        let mut nonce = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce);
        let aad_bytes = aad.bytes();
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.0.as_bytes(),
                    aad: &aad_bytes,
                },
            )
            .map_err(|_| CryptoError::Encrypt)?;
        Ok(Sealed {
            kid: kid.clone(),
            nonce: B64.encode(nonce),
            ct: B64.encode(ct),
        })
    }

    pub fn open(&self, aad: &Aad<'_>, sealed: &Sealed) -> Result<Secret, CryptoError> {
        let (_, key) = self
            .keys
            .iter()
            .find(|(kid, _)| *kid == sealed.kid)
            .ok_or_else(|| CryptoError::UnknownKid(sealed.kid.clone()))?;
        let nonce = B64
            .decode(&sealed.nonce)
            .map_err(|_| CryptoError::Malformed)?;
        if nonce.len() != NONCE_LEN {
            return Err(CryptoError::Malformed);
        }
        let ct = B64.decode(&sealed.ct).map_err(|_| CryptoError::Malformed)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| CryptoError::Decrypt)?;
        let aad_bytes = aad.bytes();
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ct,
                        aad: &aad_bytes,
                    },
                )
                .map_err(|_| CryptoError::Decrypt)?,
        );
        let text = String::from_utf8(plain.to_vec()).map_err(|_| CryptoError::Malformed)?;
        Ok(Secret::from_raw(text))
    }
}

#[cfg(test)]
#[path = "keyring_tests.rs"]
mod tests;
