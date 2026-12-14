//! The store's own users: registration, password login, and roles. The
//! first user to register becomes an admin; admins manage every user (and,
//! later, every script).

mod models;
mod service;
mod storage_postgres;

#[cfg(test)]
pub(crate) use models::FakeUser;
pub use models::{
    DeleteUser, Login, MAX_PASSWORD_CHARS, MAX_USERNAME_CHARS, MIN_PASSWORD_CHARS,
    MIN_USERNAME_CHARS, Register, Role, SetRole, User,
};
pub use service::DefaultUsersService;
pub use storage_postgres::PostgresUsersStorage;
#[cfg(test)]
pub(crate) use storage_postgres::UsersStorage;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use uuid::Uuid;

use crate::domains::api_tokens::ApiTokensError;
use crate::domains::scripts::ScriptsError;
use crate::domains::sessions::SessionsError;
use crate::tools::password::PasswordError;
use crate::tools::transactor::TransactorError;

#[derive(Debug, thiserror::Error)]
pub enum UsersError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("this username is already taken")]
    UsernameTaken,
    #[error("wrong username or password")]
    InvalidCredentials,
    #[error("user not found")]
    NotFound,
    #[error("not allowed: {0}")]
    NotAllowed(String),
}

pub type Result<T> = std::result::Result<T, UsersError>;

impl From<TransactorError> for UsersError {
    fn from(err: TransactorError) -> Self {
        UsersError::Storage(err.to_string())
    }
}

impl From<SessionsError> for UsersError {
    fn from(err: SessionsError) -> Self {
        match err {
            SessionsError::Storage(err) => UsersError::Storage(format!("sessions: {err}")),
        }
    }
}

impl From<ApiTokensError> for UsersError {
    fn from(err: ApiTokensError) -> Self {
        UsersError::Storage(format!("API tokens: {err}"))
    }
}

impl From<ScriptsError> for UsersError {
    fn from(err: ScriptsError) -> Self {
        UsersError::Storage(format!("scripts: {err}"))
    }
}

impl From<PasswordError> for UsersError {
    fn from(err: PasswordError) -> Self {
        UsersError::Storage(err.to_string())
    }
}

/// Manages users. Callers enforce who may call what (`web::auth`): only
/// admins call [`UsersService::list`], [`UsersService::set_role`] and
/// [`UsersService::delete`].
#[cfg_attr(test, automock)]
#[async_trait]
pub trait UsersService: Send + Sync {
    /// Registers a new user, an admin if it's the first one, a plain user
    /// otherwise. Usernames are case-insensitive (stored lowercased). Fails
    /// with [`UsersError::InvalidInput`] for a username or password outside
    /// the rules in `models.rs`, and [`UsersError::UsernameTaken`].
    async fn register(&self, input: Register) -> Result<User>;

    /// The user whose username and password are `input`'s. Fails with
    /// [`UsersError::InvalidCredentials`] whether the username is unknown or
    /// the password wrong, in about the same time.
    async fn authenticate(&self, input: Login) -> Result<User>;

    /// The user `id`, or `None` if there's none.
    async fn fetch(&self, id: Uuid) -> Result<Option<User>>;

    /// The user named `username` (any case), or `None` if there's none.
    async fn find_by_username(&self, username: &str) -> Result<Option<User>>;

    /// Every user, oldest first.
    async fn list(&self) -> Result<Vec<User>>;

    /// Gives `input.user_id` `input.role`. Fails with
    /// [`UsersError::NotAllowed`] if it's the actor itself (so the last
    /// admin can't demote itself), and [`UsersError::NotFound`].
    async fn set_role(&self, input: SetRole) -> Result<()>;

    /// Deletes `input.user_id` and its sessions, handing its scripts over
    /// to the deleting admin. Fails with
    /// [`UsersError::NotAllowed`] if it's the actor itself, and
    /// [`UsersError::NotFound`].
    async fn delete(&self, input: DeleteUser) -> Result<()>;
}
