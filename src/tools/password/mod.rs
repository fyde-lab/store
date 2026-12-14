mod service;

#[cfg(test)]
use mockall::automock;
pub use service::Argon2PasswordHasher;

use async_trait::async_trait;

#[derive(Debug, thiserror::Error)]
#[error("password hashing error: {0}")]
pub struct PasswordError(pub String);

/// Hashes and checks passwords, abstracted so services can be tested
/// without paying for a real key derivation.
#[cfg_attr(test, automock)]
#[async_trait]
pub trait PasswordHasher: Send + Sync {
    /// Hashes `password` with a fresh random salt, as a PHC string.
    async fn hash(&self, password: String) -> Result<String, PasswordError>;

    /// Whether `password` matches `hash`, a PHC string [`Self::hash`]
    /// returned. With `None` (an unknown user), checks `password` against a
    /// dummy hash and returns `false`, so the answer takes as long either
    /// way and doesn't tell which usernames exist.
    async fn verify(&self, password: String, hash: Option<String>) -> Result<bool, PasswordError>;
}
