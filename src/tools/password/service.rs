use std::sync::Arc;

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher as _, PasswordVerifier as _};
use async_trait::async_trait;
use tokio::sync::Semaphore;

use super::{PasswordError, PasswordHasher};

/// How many hashes run at once. Argon2id is deliberately expensive (19 MiB
/// and two passes each, OWASP's minimum), so a burst of logins queues here
/// rather than taking every core and as much memory as it likes.
const MAX_CONCURRENT_HASHES: usize = 4;

/// [`PasswordHasher`] backed by Argon2id with the `argon2` crate's default
/// parameters (OWASP's recommended minimum: m=19 MiB, t=2, p=1). Hashing
/// runs on the blocking thread pool, never on the async workers.
#[derive(Clone)]
pub struct Argon2PasswordHasher {
    permits: Arc<Semaphore>,
    /// Checked against for unknown users (see [`PasswordHasher::verify`]),
    /// hashed once at startup so it has the same parameters as real ones.
    dummy_hash: Arc<String>,
}

impl Argon2PasswordHasher {
    pub fn new() -> Result<Self, PasswordError> {
        Ok(Self {
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_HASHES)),
            dummy_hash: Arc::new(hash_blocking("fyde-store dummy password")?),
        })
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, PasswordError> + Send + 'static,
    ) -> Result<T, PasswordError> {
        let _permit =
            self.permits.acquire().await.map_err(|err| {
                PasswordError(format!("failed to wait for a hashing slot: {err}"))
            })?;
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|err| PasswordError(format!("hashing task failed: {err}")))?
    }
}

fn hash_blocking(password: &str) -> Result<String, PasswordError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| PasswordError(format!("failed to hash a password: {err}")))
}

fn verify_blocking(password: &str, hash: &str) -> Result<bool, PasswordError> {
    let parsed = PasswordHash::new(hash)
        .map_err(|err| PasswordError(format!("failed to parse a stored hash: {err}")))?;
    match Argon2::default().verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(argon2::password_hash::Error::Password) => Ok(false),
        Err(err) => Err(PasswordError(format!("failed to verify a password: {err}"))),
    }
}

#[async_trait]
impl PasswordHasher for Argon2PasswordHasher {
    async fn hash(&self, password: String) -> Result<String, PasswordError> {
        self.blocking(move || hash_blocking(&password)).await
    }

    async fn verify(&self, password: String, hash: Option<String>) -> Result<bool, PasswordError> {
        let known = hash.is_some();
        let hash = hash.unwrap_or_else(|| self.dummy_hash.as_ref().clone());
        let matches = self
            .blocking(move || verify_blocking(&password, &hash))
            .await?;
        Ok(known && matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_hash_matches_its_password_only() {
        let hasher = Argon2PasswordHasher::new().unwrap();

        let hash = hasher.hash("correct horse".to_string()).await.unwrap();

        assert!(hash.starts_with("$argon2id$"));
        assert!(
            hasher
                .verify("correct horse".to_string(), Some(hash.clone()))
                .await
                .unwrap()
        );
        assert!(
            !hasher
                .verify("wrong horse".to_string(), Some(hash))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn hashes_are_salted() {
        let hasher = Argon2PasswordHasher::new().unwrap();

        let a = hasher.hash("same".to_string()).await.unwrap();
        let b = hasher.hash("same".to_string()).await.unwrap();

        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn an_unknown_user_never_matches() {
        let hasher = Argon2PasswordHasher::new().unwrap();

        assert!(
            !hasher
                .verify("fyde-store dummy password".to_string(), None)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_malformed_hash_is_an_error() {
        let hasher = Argon2PasswordHasher::new().unwrap();

        assert!(
            hasher
                .verify("x".to_string(), Some("not a hash".to_string()))
                .await
                .is_err()
        );
    }
}
