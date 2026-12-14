//! Web sessions: what the session cookie stands for. A session belongs to
//! one user and lasts [`SESSION_TTL`] from its login, or until logout or the
//! user's deletion. Only each token's digest is stored ([`token_digest`]).

mod models;
mod service;
mod storage_postgres;

#[cfg(test)]
pub(crate) use models::FakeSession;
pub use models::{NewSession, Session};
#[cfg(test)]
pub(crate) use service::token_digest;
pub use service::{DefaultSessionsService, SESSION_TTL};
pub use storage_postgres::PostgresSessionsStorage;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use uuid::Uuid;

use crate::tools::transactor::TransactorError;

#[derive(Debug, thiserror::Error)]
pub enum SessionsError {
    #[error("storage error: {0}")]
    Storage(String),
}

pub type Result<T> = std::result::Result<T, SessionsError>;

impl From<TransactorError> for SessionsError {
    fn from(err: TransactorError) -> Self {
        SessionsError::Storage(err.to_string())
    }
}

#[cfg_attr(test, automock)]
#[async_trait]
pub trait SessionsService: Send + Sync {
    /// Opens a session for `user_id`, returning it with its token, the only
    /// time the token itself is ever available.
    async fn create(&self, user_id: Uuid) -> Result<NewSession>;

    /// The unexpired session whose token is `token`, or `None` if there's
    /// none (unknown, expired, or logged out).
    async fn authenticate(&self, token: &str) -> Result<Option<Session>>;

    /// Closes the session whose token is `token`. Closing an unknown one is
    /// a no-op.
    async fn revoke(&self, token: &str) -> Result<()>;

    /// Deletes every session of `user_id`, returning how many there were.
    async fn delete_all_for_user(&self, user_id: Uuid) -> Result<u64>;
}
