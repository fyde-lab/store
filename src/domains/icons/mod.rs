//! Images shown for scripts, stored once per distinct content and never
//! changed afterwards, so they're cached by id for good.

mod models;
mod service;
mod storage_postgres;

#[cfg(test)]
pub(crate) use models::fake_png;
pub use models::{Icon, MAX_ICON_SIZE, image_type};
pub use service::DefaultIconsService;
pub use storage_postgres::PostgresIconsStorage;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use uuid::Uuid;

use crate::tools::transactor::TransactorError;

#[derive(Debug, thiserror::Error)]
pub enum IconsError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid icon: {0}")]
    InvalidInput(String),
}

pub type Result<T> = std::result::Result<T, IconsError>;

impl From<TransactorError> for IconsError {
    fn from(err: TransactorError) -> Self {
        IconsError::Storage(err.to_string())
    }
}

#[cfg_attr(test, automock)]
#[async_trait]
pub trait IconsService: Send + Sync {
    /// Stores `content`, or finds the icon already holding the same bytes,
    /// returning its id. Fails with [`IconsError::InvalidInput`] unless it's
    /// a PNG, JPEG or WebP image of at most [`MAX_ICON_SIZE`] bytes.
    async fn create(&self, content: Vec<u8>) -> Result<Uuid>;

    /// The icon `id`, or `None` if there's none.
    async fn fetch(&self, id: Uuid) -> Result<Option<Icon>>;

    /// Copies `icon` from fyde-server, keeping its id, returning the id
    /// scripts must use for it: its own, or the one of an icon already
    /// holding the same bytes. Importing it again changes nothing.
    async fn import(&self, icon: Icon) -> Result<Uuid>;
}
