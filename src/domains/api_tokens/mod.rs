//! API tokens: what a program calling the store's write API (`/api/v1/...`
//! with `Authorization: Bearer <token>`) presents, acting as the user who
//! created it. A token lasts until its user revokes it or is deleted. Only
//! each token's digest is stored (`sessions::token_digest`).

mod models;
mod service;
mod storage_postgres;

#[cfg(test)]
pub(crate) use models::FakeApiToken;
pub use models::{ApiToken, CreateApiToken, MAX_API_TOKEN_NAME_LEN, MAX_API_TOKENS, NewApiToken};
pub use service::{API_TOKEN_PREFIX, DefaultApiTokensService};
pub use storage_postgres::PostgresApiTokensStorage;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use uuid::Uuid;

use crate::tools::transactor::TransactorError;

#[derive(Debug, thiserror::Error)]
pub enum ApiTokensError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid token: {0}")]
    InvalidInput(String),
    #[error("token not found")]
    NotFound,
    #[error("{0}")]
    LimitReached(String),
}

pub type Result<T> = std::result::Result<T, ApiTokensError>;

impl From<TransactorError> for ApiTokensError {
    fn from(err: TransactorError) -> Self {
        ApiTokensError::Storage(err.to_string())
    }
}

#[cfg_attr(test, automock)]
#[async_trait]
pub trait ApiTokensService: Send + Sync {
    /// Creates a token for `input.user_id`, returning it with the token
    /// itself, the only time it's ever available. Fails with
    /// [`ApiTokensError::InvalidInput`] for a blank or too long name, and
    /// [`ApiTokensError::LimitReached`] once the user has
    /// [`MAX_API_TOKENS`].
    async fn create(&self, input: CreateApiToken) -> Result<NewApiToken>;

    /// `user_id`'s tokens, newest first.
    async fn list(&self, user_id: Uuid) -> Result<Vec<ApiToken>>;

    /// The token whose value is `token`, recording that it was used, or
    /// `None` if there's none (unknown or revoked).
    async fn authenticate(&self, token: &str) -> Result<Option<ApiToken>>;

    /// Revokes `user_id`'s token `token_id`. Fails with
    /// [`ApiTokensError::NotFound`] if `user_id` has no such token.
    async fn revoke(&self, user_id: Uuid, token_id: Uuid) -> Result<()>;

    /// Deletes every token of `user_id`, returning how many there were.
    async fn delete_all_for_user(&self, user_id: Uuid) -> Result<u64>;
}
