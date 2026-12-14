use std::time::SystemTime;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::{ApiToken, ApiTokensError, Result};
use crate::tools::time::{from_unix_secs, to_unix_secs};
use crate::tools::transactor::{self, Connection};

/// Persistence for API tokens, no business logic involved.
#[cfg_attr(test, automock)]
#[async_trait]
pub trait ApiTokensStorage: Send + Sync {
    async fn insert(&self, api_token: &ApiToken) -> Result<()>;

    async fn count_for_user(&self, user_id: Uuid) -> Result<u64>;

    /// `user_id`'s tokens, newest first.
    async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<ApiToken>>;

    async fn fetch_by_token_digest(&self, digest: &str) -> Result<Option<ApiToken>>;

    async fn set_last_used(&self, id: Uuid, at: SystemTime) -> Result<()>;

    /// Deletes `user_id`'s token `id`, returning whether there was one.
    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<bool>;

    /// Deletes every token of `user_id`, returning how many there were.
    async fn delete_by_user(&self, user_id: Uuid) -> Result<u64>;
}

pub struct PostgresApiTokensStorage {
    pool: PgPool,
}

impl PostgresApiTokensStorage {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The connection every query here runs on: the caller's transaction if
    /// there is one (see [`transactor::acquire`]).
    async fn connection(&self) -> Result<Connection> {
        transactor::acquire(&self.pool).await.map_err(|err| {
            ApiTokensError::Storage(format!("failed to acquire a database connection: {err}"))
        })
    }
}

fn row_to_api_token(row: &sqlx::postgres::PgRow) -> Result<ApiToken> {
    let get =
        |err: sqlx::Error| ApiTokensError::Storage(format!("failed to read an API token: {err}"));
    let last_used_at: Option<i64> = row.try_get("last_used_at").map_err(get)?;
    Ok(ApiToken {
        id: row.try_get("id").map_err(get)?,
        user_id: row.try_get("user_id").map_err(get)?,
        name: row.try_get("name").map_err(get)?,
        token_digest: row.try_get("token_digest").map_err(get)?,
        created_at: from_unix_secs(row.try_get("created_at").map_err(get)?),
        last_used_at: last_used_at.map(from_unix_secs),
    })
}

#[async_trait]
impl ApiTokensStorage for PostgresApiTokensStorage {
    async fn insert(&self, api_token: &ApiToken) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query(
            "INSERT INTO api_tokens (id, user_id, name, token_digest, created_at, last_used_at) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(api_token.id)
        .bind(api_token.user_id)
        .bind(&api_token.name)
        .bind(&api_token.token_digest)
        .bind(to_unix_secs(api_token.created_at))
        .bind(api_token.last_used_at.map(to_unix_secs))
        .execute(&mut *conn)
        .await
        .map_err(|err| ApiTokensError::Storage(format!("failed to insert an API token: {err}")))?;
        Ok(())
    }

    async fn count_for_user(&self, user_id: Uuid) -> Result<u64> {
        let mut conn = self.connection().await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(|err| {
                ApiTokensError::Storage(format!("failed to count a user's API tokens: {err}"))
            })?;
        Ok(count.unsigned_abs())
    }

    async fn list_for_user(&self, user_id: Uuid) -> Result<Vec<ApiToken>> {
        let mut conn = self.connection().await?;
        let rows = sqlx::query(
            "SELECT id, user_id, name, token_digest, created_at, last_used_at FROM api_tokens \
             WHERE user_id = $1 ORDER BY created_at DESC, id DESC",
        )
        .bind(user_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(|err| {
            ApiTokensError::Storage(format!("failed to list a user's API tokens: {err}"))
        })?;
        rows.iter().map(row_to_api_token).collect()
    }

    async fn fetch_by_token_digest(&self, digest: &str) -> Result<Option<ApiToken>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT id, user_id, name, token_digest, created_at, last_used_at FROM api_tokens \
             WHERE token_digest = $1",
        )
        .bind(digest)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| ApiTokensError::Storage(format!("failed to fetch an API token: {err}")))?;
        row.as_ref().map(row_to_api_token).transpose()
    }

    async fn set_last_used(&self, id: Uuid, at: SystemTime) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query("UPDATE api_tokens SET last_used_at = $1 WHERE id = $2")
            .bind(to_unix_secs(at))
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(|err| {
                ApiTokensError::Storage(format!("failed to record an API token's use: {err}"))
            })?;
        Ok(())
    }

    async fn delete(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("DELETE FROM api_tokens WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .execute(&mut *conn)
            .await
            .map_err(|err| {
                ApiTokensError::Storage(format!("failed to delete an API token: {err}"))
            })?;
        Ok(result.rows_affected() > 0)
    }

    async fn delete_by_user(&self, user_id: Uuid) -> Result<u64> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("DELETE FROM api_tokens WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *conn)
            .await
            .map_err(|err| {
                ApiTokensError::Storage(format!("failed to delete a user's API tokens: {err}"))
            })?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::api_tokens::FakeApiToken;
    use crate::domains::users::{FakeUser, PostgresUsersStorage, UsersStorage};
    use crate::testing::time;
    use crate::tools::postgres::TestDatabase;

    async fn setup() -> (TestDatabase, PostgresApiTokensStorage, Uuid) {
        let db = TestDatabase::create().await.unwrap();
        let user = FakeUser::new().build();
        PostgresUsersStorage::new(db.pool().clone())
            .insert(&user, "hash")
            .await
            .unwrap();
        let storage = PostgresApiTokensStorage::new(db.pool().clone());
        (db, storage, user.id)
    }

    #[tokio::test]
    async fn inserts_lists_and_fetches_tokens() {
        let (_db, storage, user_id) = setup().await;
        let older = FakeApiToken::new()
            .with_user_id(user_id)
            .with_created_at(time(1_700_000_000))
            .build();
        let newer = FakeApiToken::new()
            .with_user_id(user_id)
            .with_created_at(time(1_700_000_100))
            .build();
        storage.insert(&older).await.unwrap();
        storage.insert(&newer).await.unwrap();

        assert_eq!(
            storage.list_for_user(user_id).await.unwrap(),
            vec![newer.clone(), older.clone()]
        );
        assert_eq!(storage.count_for_user(user_id).await.unwrap(), 2);
        assert_eq!(
            storage
                .fetch_by_token_digest(&older.token_digest)
                .await
                .unwrap(),
            Some(older)
        );
        assert_eq!(storage.fetch_by_token_digest("nope").await.unwrap(), None);
    }

    #[tokio::test]
    async fn records_a_tokens_last_use() {
        let (_db, storage, user_id) = setup().await;
        let token = FakeApiToken::new().with_user_id(user_id).build();
        storage.insert(&token).await.unwrap();

        storage
            .set_last_used(token.id, time(1_800_000_000))
            .await
            .unwrap();

        assert_eq!(
            storage
                .fetch_by_token_digest(&token.token_digest)
                .await
                .unwrap()
                .unwrap()
                .last_used_at,
            Some(time(1_800_000_000))
        );
    }

    #[tokio::test]
    async fn deletes_only_its_owners_token() {
        let (_db, storage, user_id) = setup().await;
        let token = FakeApiToken::new().with_user_id(user_id).build();
        storage.insert(&token).await.unwrap();

        assert!(!storage.delete(Uuid::now_v7(), token.id).await.unwrap());
        assert!(storage.delete(user_id, token.id).await.unwrap());
        assert_eq!(storage.count_for_user(user_id).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn deletes_every_token_of_a_user() {
        let (_db, storage, user_id) = setup().await;
        for _ in 0..2 {
            storage
                .insert(&FakeApiToken::new().with_user_id(user_id).build())
                .await
                .unwrap();
        }

        assert_eq!(storage.delete_by_user(user_id).await.unwrap(), 2);
        assert!(storage.list_for_user(user_id).await.unwrap().is_empty());
    }
}
