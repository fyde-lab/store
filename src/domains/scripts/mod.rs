//! Scripts and their review. A script is an id and an owner; each upload is
//! a new numbered version that waits for an admin's review. Only the latest
//! approved version is ever served to fyde, so a pending update never hides
//! the live one. Owners manage their own scripts, admins every script.

pub mod manifest;
mod models;
mod service;
mod storage_postgres;

pub use models::{
    Actor, Decision, DeleteScript, ListingStatus, PendingVersion, Review, ReviewStatus,
    ReviewVersion, SCRIPT_TYPES, Script, ScriptContent, ScriptDetails, ScriptParameter,
    ScriptParameterType, ScriptSummary, ScriptVersion, Upload, UploadVersion, VersionDetails,
    VersionSummary,
};
#[cfg(test)]
pub(crate) use models::{FakeContent, FakeScript, FakeScriptVersion};
pub use service::DefaultScriptsService;
pub use storage_postgres::PostgresScriptsStorage;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use uuid::Uuid;

use crate::domains::icons::IconsError;
use crate::tools::transactor::TransactorError;

#[derive(Debug, thiserror::Error)]
pub enum ScriptsError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid script: {0}")]
    InvalidInput(String),
    #[error("script not found")]
    NotFound,
    #[error("not allowed: {0}")]
    NotAllowed(String),
}

pub type Result<T> = std::result::Result<T, ScriptsError>;

impl From<TransactorError> for ScriptsError {
    fn from(err: TransactorError) -> Self {
        ScriptsError::Storage(err.to_string())
    }
}

impl From<IconsError> for ScriptsError {
    fn from(err: IconsError) -> Self {
        match err {
            IconsError::InvalidInput(message) => {
                ScriptsError::InvalidInput(format!("icon: {message}"))
            }
            IconsError::Storage(err) => ScriptsError::Storage(format!("icons: {err}")),
        }
    }
}

#[cfg_attr(test, automock)]
#[async_trait]
pub trait ScriptsService: Send + Sync {
    /// Creates a script owned by `input.actor`, its version 1 pending
    /// review, returning its id. Fails with [`ScriptsError::InvalidInput`]
    /// for content or an icon outside the rules in `models.rs`.
    async fn upload(&self, input: Upload) -> Result<Uuid>;

    /// Adds a version to `input.script_id`, pending review, superseding any
    /// version of it still pending, and returns its number. Only its owner
    /// or an admin may ([`ScriptsError::NotAllowed`]).
    async fn upload_version(&self, input: UploadVersion) -> Result<u64>;

    /// Approves or rejects a version. Only admins may, only the script's
    /// latest version, and only while it's pending
    /// ([`ScriptsError::NotAllowed`]). Rejecting needs a note
    /// ([`ScriptsError::InvalidInput`]).
    async fn review(&self, input: ReviewVersion) -> Result<()>;

    /// Deletes a script with all its versions. Only its owner or an admin
    /// may.
    async fn delete(&self, input: DeleteScript) -> Result<()>;

    /// Every script, whatever its status, ordered by name: the public
    /// listing.
    async fn list(&self) -> Result<Vec<ScriptSummary>>;

    /// Every script `owner_id` owns, ordered by name.
    async fn list_owned(&self, owner_id: Uuid) -> Result<Vec<ScriptSummary>>;

    /// A script with its whole history as `viewer` may see it, or `None`
    /// if there's none.
    async fn details(
        &self,
        viewer: Option<Actor>,
        script_id: Uuid,
    ) -> Result<Option<ScriptDetails>>;

    /// A version with its content. An approved version is public; any other
    /// is only shown to the script's owner and to admins, and is
    /// [`ScriptsError::NotFound`] to anyone else.
    async fn fetch_version(
        &self,
        viewer: Option<Actor>,
        script_id: Uuid,
        version: u64,
    ) -> Result<VersionDetails>;

    /// Every version awaiting review, oldest upload first.
    async fn list_pending(&self) -> Result<Vec<PendingVersion>>;

    /// Gives every script of `from` to `to` (when `from` is deleted),
    /// returning how many there were.
    async fn transfer_ownership(&self, from: Uuid, to: Uuid) -> Result<u64>;
}
