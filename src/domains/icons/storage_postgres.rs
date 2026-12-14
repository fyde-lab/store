use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::{Icon, IconsError, Result};
use crate::tools::time::{from_unix_secs, to_unix_secs};
use crate::tools::transactor::{self, Connection};

#[cfg_attr(test, automock)]
#[async_trait]
pub trait IconsStorage: Send + Sync {
    async fn insert(&self, icon: &Icon) -> Result<()>;

    /// The id of the icon whose content has `checksum`, if any.
    async fn find_by_checksum(&self, checksum: &str) -> Result<Option<Uuid>>;

    async fn fetch(&self, id: Uuid) -> Result<Option<Icon>>;
}

pub struct PostgresIconsStorage {
    pool: PgPool,
}

impl PostgresIconsStorage {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The connection every query here runs on: the caller's transaction if
    /// there is one (see [`transactor::acquire`]).
    async fn connection(&self) -> Result<Connection> {
        transactor::acquire(&self.pool).await.map_err(|err| {
            IconsError::Storage(format!("failed to acquire a database connection: {err}"))
        })
    }
}

#[async_trait]
impl IconsStorage for PostgresIconsStorage {
    async fn insert(&self, icon: &Icon) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query(
            "INSERT INTO icons (id, content, checksum, created_at) VALUES ($1, $2, $3, $4)",
        )
        .bind(icon.id)
        .bind(&icon.content)
        .bind(&icon.checksum)
        .bind(to_unix_secs(icon.created_at))
        .execute(&mut *conn)
        .await
        .map_err(|err| IconsError::Storage(format!("failed to insert an icon: {err}")))?;
        Ok(())
    }

    async fn find_by_checksum(&self, checksum: &str) -> Result<Option<Uuid>> {
        let mut conn = self.connection().await?;
        sqlx::query_scalar("SELECT id FROM icons WHERE checksum = $1")
            .bind(checksum)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|err| IconsError::Storage(format!("failed to find an icon: {err}")))
    }

    async fn fetch(&self, id: Uuid) -> Result<Option<Icon>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query("SELECT id, content, checksum, created_at FROM icons WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|err| IconsError::Storage(format!("failed to fetch an icon: {err}")))?;
        row.map(|row| {
            let get =
                |err: sqlx::Error| IconsError::Storage(format!("failed to read an icon: {err}"));
            Ok(Icon {
                id: row.try_get("id").map_err(get)?,
                content: row.try_get("content").map_err(get)?,
                checksum: row.try_get("checksum").map_err(get)?,
                created_at: from_unix_secs(row.try_get("created_at").map_err(get)?),
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::icons::models::fake_png;
    use crate::testing::time;
    use crate::tools::postgres::TestDatabase;

    #[tokio::test]
    async fn inserts_fetches_and_finds_by_checksum() {
        let db = TestDatabase::create().await.unwrap();
        let storage = PostgresIconsStorage::new(db.pool().clone());
        let icon = Icon {
            id: Uuid::now_v7(),
            content: fake_png(b"x"),
            checksum: "abc".to_string(),
            created_at: time(1_000),
        };

        storage.insert(&icon).await.unwrap();

        assert_eq!(storage.fetch(icon.id).await.unwrap(), Some(icon.clone()));
        assert_eq!(
            storage.find_by_checksum("abc").await.unwrap(),
            Some(icon.id)
        );
        assert_eq!(storage.find_by_checksum("def").await.unwrap(), None);
        assert_eq!(storage.fetch(Uuid::now_v7()).await.unwrap(), None);
    }
}
