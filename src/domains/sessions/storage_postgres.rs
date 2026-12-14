use std::time::SystemTime;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::{Result, Session, SessionsError};
use crate::tools::time::{from_unix_secs, to_unix_secs};
use crate::tools::transactor::{self, Connection};

/// Persistence for sessions, no business logic (token generation, expiry
/// rules) involved.
#[cfg_attr(test, automock)]
#[async_trait]
pub trait SessionsStorage: Send + Sync {
    async fn insert(&self, session: &Session) -> Result<()>;

    /// The session whose token has `digest` and that hasn't expired as of
    /// `now`, if any.
    async fn fetch_by_token_digest(&self, digest: &str, now: SystemTime)
    -> Result<Option<Session>>;

    /// Deletes the session whose token has `digest`, returning whether
    /// there was one.
    async fn delete_by_token_digest(&self, digest: &str) -> Result<bool>;

    /// Deletes every session of `user_id`, returning how many there were.
    async fn delete_by_user(&self, user_id: Uuid) -> Result<u64>;
}

pub struct PostgresSessionsStorage {
    pool: PgPool,
}

impl PostgresSessionsStorage {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The connection every query here runs on: the caller's transaction if
    /// there is one (see [`transactor::acquire`]).
    async fn connection(&self) -> Result<Connection> {
        transactor::acquire(&self.pool).await.map_err(|err| {
            SessionsError::Storage(format!("failed to acquire a database connection: {err}"))
        })
    }
}

fn row_to_session(row: &sqlx::postgres::PgRow) -> Result<Session> {
    let get = |err: sqlx::Error| SessionsError::Storage(format!("failed to read a session: {err}"));
    Ok(Session {
        id: row.try_get("id").map_err(get)?,
        user_id: row.try_get("user_id").map_err(get)?,
        token_digest: row.try_get("token_digest").map_err(get)?,
        created_at: from_unix_secs(row.try_get("created_at").map_err(get)?),
        expires_at: from_unix_secs(row.try_get("expires_at").map_err(get)?),
    })
}

#[async_trait]
impl SessionsStorage for PostgresSessionsStorage {
    async fn insert(&self, session: &Session) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query(
            "INSERT INTO sessions (id, user_id, token_digest, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(session.id)
        .bind(session.user_id)
        .bind(&session.token_digest)
        .bind(to_unix_secs(session.created_at))
        .bind(to_unix_secs(session.expires_at))
        .execute(&mut *conn)
        .await
        .map_err(|err| SessionsError::Storage(format!("failed to insert a session: {err}")))?;
        Ok(())
    }

    async fn fetch_by_token_digest(
        &self,
        digest: &str,
        now: SystemTime,
    ) -> Result<Option<Session>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT id, user_id, token_digest, created_at, expires_at FROM sessions \
             WHERE token_digest = $1 AND expires_at > $2",
        )
        .bind(digest)
        .bind(to_unix_secs(now))
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| SessionsError::Storage(format!("failed to fetch a session: {err}")))?;
        row.as_ref().map(row_to_session).transpose()
    }

    async fn delete_by_token_digest(&self, digest: &str) -> Result<bool> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("DELETE FROM sessions WHERE token_digest = $1")
            .bind(digest)
            .execute(&mut *conn)
            .await
            .map_err(|err| SessionsError::Storage(format!("failed to delete a session: {err}")))?;
        Ok(result.rows_affected() > 0)
    }

    async fn delete_by_user(&self, user_id: Uuid) -> Result<u64> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *conn)
            .await
            .map_err(|err| {
                SessionsError::Storage(format!("failed to delete a user's sessions: {err}"))
            })?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::domains::sessions::FakeSession;
    use crate::domains::users::{FakeUser, PostgresUsersStorage, UsersStorage};
    use crate::tools::postgres::TestDatabase;

    async fn setup() -> (TestDatabase, PostgresSessionsStorage, Uuid) {
        let db = TestDatabase::create().await.unwrap();
        let user = FakeUser::new().build();
        PostgresUsersStorage::new(db.pool().clone())
            .insert(&user, "hash")
            .await
            .unwrap();
        let storage = PostgresSessionsStorage::new(db.pool().clone());
        (db, storage, user.id)
    }

    #[tokio::test]
    async fn fetches_an_unexpired_session_by_digest() {
        let (_db, storage, user_id) = setup().await;
        let session = FakeSession::new()
            .with_user_id(user_id)
            .with_token_digest("abc")
            .build();
        storage.insert(&session).await.unwrap();

        let fetched = storage
            .fetch_by_token_digest("abc", session.created_at)
            .await
            .unwrap();

        assert_eq!(fetched, Some(session));
    }

    #[tokio::test]
    async fn an_expired_session_is_not_found() {
        let (_db, storage, user_id) = setup().await;
        let session = FakeSession::new()
            .with_user_id(user_id)
            .with_token_digest("abc")
            .build();
        storage.insert(&session).await.unwrap();

        let fetched = storage
            .fetch_by_token_digest("abc", session.expires_at)
            .await
            .unwrap();

        assert_eq!(fetched, None);
    }

    #[tokio::test]
    async fn an_unknown_digest_is_not_found() {
        let (_db, storage, _) = setup().await;

        let fetched = storage
            .fetch_by_token_digest("nope", SystemTime::UNIX_EPOCH)
            .await
            .unwrap();

        assert_eq!(fetched, None);
    }

    #[tokio::test]
    async fn deletes_by_digest() {
        let (_db, storage, user_id) = setup().await;
        let session = FakeSession::new()
            .with_user_id(user_id)
            .with_token_digest("abc")
            .build();
        storage.insert(&session).await.unwrap();

        assert!(storage.delete_by_token_digest("abc").await.unwrap());
        assert!(!storage.delete_by_token_digest("abc").await.unwrap());
        assert_eq!(
            storage
                .fetch_by_token_digest("abc", session.created_at)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn deletes_every_session_of_a_user() {
        let (_db, storage, user_id) = setup().await;
        for digest in ["a", "b"] {
            let session = FakeSession::new()
                .with_user_id(user_id)
                .with_token_digest(digest)
                .with_expires_at(SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000))
                .build();
            storage.insert(&session).await.unwrap();
        }

        assert_eq!(storage.delete_by_user(user_id).await.unwrap(), 2);
        assert_eq!(storage.delete_by_user(user_id).await.unwrap(), 0);
    }
}
