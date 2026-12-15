//! Scripts and their review. A script is an id and an owner; each upload is
//! a new numbered version that waits for an admin's review. Only the latest
//! approved version is ever served to fyde, so a pending update never hides
//! the live one. Owners manage their own scripts, admins every script.

pub mod manifest;
mod models;
mod service;
mod storage_postgres;

pub use models::{
    Actor, Decision, DeleteScript, ImportScript, ListingStatus, LiveScript, PendingVersion,
    Publish, Published, Review, ReviewStatus, ReviewVersion, SCRIPT_TYPES, Script, ScriptContent,
    ScriptDetails, ScriptParameter, ScriptParameterType, ScriptSummary, ScriptVersion, Upload,
    UploadVersion, VersionDetails, VersionSummary,
};
#[cfg(test)]
pub(crate) use models::{FakeContent, FakeScript, FakeScriptVersion};
pub use service::DefaultScriptsService;
pub use storage_postgres::PostgresScriptsStorage;
/// The [`LiveScript`] an approved [`ScriptVersion`] serves as.
pub use storage_postgres::live as storage_live;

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

    /// Publishes `input.content` as `input.actor`: a new version of the
    /// actor's own script named `input.content.name` (the oldest, if
    /// several), or a new script, either pending review. Nothing is added
    /// when that script's latest version already holds the same content and
    /// icon. Fails with [`ScriptsError::InvalidInput`] like
    /// [`Self::upload`].
    async fn publish(&self, input: Publish) -> Result<Published>;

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

    /// Every script with an approved version, at that version, most
    /// recently approved first, without their sources: what fyde-server
    /// lists.
    async fn list_live(&self) -> Result<Vec<LiveScript>>;

    /// `script_id` at its latest approved version, with its source, or
    /// `None` if it has none (or doesn't exist): what fyde-server fetches.
    async fn fetch_live(&self, script_id: Uuid) -> Result<Option<LiveScript>>;

    /// Copies a script from fyde-server, returning `false` without changing
    /// anything if a script with its id is already here (so the import can
    /// run again). Fails with [`ScriptsError::InvalidInput`] for content
    /// outside the store's bounds.
    async fn import(&self, input: ImportScript) -> Result<bool>;

    /// Gives every script of `from` to `to` (when `from` is deleted),
    /// returning how many there were.
    async fn transfer_ownership(&self, from: Uuid, to: Uuid) -> Result<u64>;
}
