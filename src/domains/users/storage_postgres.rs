use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::{Result, Role, User, UsersError};
use crate::tools::time::{from_unix_secs, to_unix_secs};
use crate::tools::transactor::{self, Connection};

/// Persistence for users, no business logic (validation, the first-admin
/// rule) involved.
#[cfg_attr(test, automock)]
#[async_trait]
pub trait UsersStorage: Send + Sync {
    /// Inserts `user` with its password hash. Fails if the username is
    /// taken: callers check first, inside the same unit of work.
    async fn insert(&self, user: &User, password_hash: &str) -> Result<()>;

    /// How many users there are.
    async fn count(&self) -> Result<u64>;

    async fn fetch_by_id(&self, id: Uuid) -> Result<Option<User>>;

    /// The user named `username` (already lowercased), with its password
    /// hash.
    async fn fetch_with_hash_by_username(&self, username: &str) -> Result<Option<(User, String)>>;

    /// Every user, oldest first.
    async fn list(&self) -> Result<Vec<User>>;

    /// Sets `id`'s role, returning whether the user exists.
    async fn set_role(&self, id: Uuid, role: Role) -> Result<bool>;

    /// Deletes user `id`, returning whether it existed. Every row
    /// referencing it must be gone already.
    async fn delete(&self, id: Uuid) -> Result<bool>;
}

pub struct PostgresUsersStorage {
    pool: PgPool,
}

impl PostgresUsersStorage {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The connection every query here runs on: the caller's transaction if
    /// there is one (see [`transactor::acquire`]).
    async fn connection(&self) -> Result<Connection> {
        transactor::acquire(&self.pool).await.map_err(|err| {
            UsersError::Storage(format!("failed to acquire a database connection: {err}"))
        })
    }
}

fn row_to_user(row: &sqlx::postgres::PgRow) -> Result<User> {
    let get = |err: sqlx::Error| UsersError::Storage(format!("failed to read a user: {err}"));
    let role: String = row.try_get("role").map_err(get)?;
    Ok(User {
        id: row.try_get("id").map_err(get)?,
        username: row.try_get("username").map_err(get)?,
        role: Role::parse(&role)
            .ok_or_else(|| UsersError::Storage(format!("unknown role {role:?}")))?,
        created_at: from_unix_secs(row.try_get("created_at").map_err(get)?),
    })
}

#[async_trait]
impl UsersStorage for PostgresUsersStorage {
    async fn insert(&self, user: &User, password_hash: &str) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(user.id)
        .bind(&user.username)
        .bind(password_hash)
        .bind(user.role.as_str())
        .bind(to_unix_secs(user.created_at))
        .execute(&mut *conn)
        .await
        .map_err(|err| UsersError::Storage(format!("failed to insert a user: {err}")))?;
        Ok(())
    }

    async fn count(&self) -> Result<u64> {
        let mut conn = self.connection().await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&mut *conn)
            .await
            .map_err(|err| UsersError::Storage(format!("failed to count users: {err}")))?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    async fn fetch_by_id(&self, id: Uuid) -> Result<Option<User>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query("SELECT id, username, role, created_at FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|err| UsersError::Storage(format!("failed to fetch a user: {err}")))?;
        row.as_ref().map(row_to_user).transpose()
    }

    async fn fetch_with_hash_by_username(&self, username: &str) -> Result<Option<(User, String)>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT id, username, role, created_at, password_hash FROM users WHERE username = $1",
        )
        .bind(username)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| UsersError::Storage(format!("failed to fetch a user by name: {err}")))?;
        row.map(|row| {
            let hash = row.try_get("password_hash").map_err(|err| {
                UsersError::Storage(format!("failed to read a password hash: {err}"))
            })?;
            Ok((row_to_user(&row)?, hash))
        })
        .transpose()
    }

    async fn list(&self) -> Result<Vec<User>> {
        let mut conn = self.connection().await?;
        let rows =
            sqlx::query("SELECT id, username, role, created_at FROM users ORDER BY created_at, id")
                .fetch_all(&mut *conn)
                .await
                .map_err(|err| UsersError::Storage(format!("failed to list users: {err}")))?;
        rows.iter().map(row_to_user).collect()
    }

    async fn set_role(&self, id: Uuid, role: Role) -> Result<bool> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("UPDATE users SET role = $2 WHERE id = $1")
            .bind(id)
            .bind(role.as_str())
            .execute(&mut *conn)
            .await
            .map_err(|err| UsersError::Storage(format!("failed to set a user's role: {err}")))?;
        Ok(result.rows_affected() > 0)
    }

    async fn delete(&self, id: Uuid) -> Result<bool> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(|err| UsersError::Storage(format!("failed to delete a user: {err}")))?;
        Ok(result.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::users::FakeUser;
    use crate::testing::time;
    use crate::tools::postgres::TestDatabase;

    async fn setup() -> (TestDatabase, PostgresUsersStorage) {
        let db = TestDatabase::create().await.unwrap();
        let storage = PostgresUsersStorage::new(db.pool().clone());
        (db, storage)
    }

    #[tokio::test]
    async fn inserts_and_fetches_a_user() {
        let (_db, storage) = setup().await;
        let user = FakeUser::new().with_role(Role::Admin).build();

        storage.insert(&user, "hash").await.unwrap();

        assert_eq!(
            storage.fetch_by_id(user.id).await.unwrap(),
            Some(user.clone())
        );
        assert_eq!(
            storage
                .fetch_with_hash_by_username(&user.username)
                .await
                .unwrap(),
            Some((user, "hash".to_string()))
        );
    }

    #[tokio::test]
    async fn unknown_users_are_none() {
        let (_db, storage) = setup().await;

        assert_eq!(storage.fetch_by_id(Uuid::now_v7()).await.unwrap(), None);
        assert_eq!(
            storage.fetch_with_hash_by_username("nobody").await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn a_taken_username_is_refused() {
        let (_db, storage) = setup().await;
        storage
            .insert(&FakeUser::new().with_username("jane").build(), "hash")
            .await
            .unwrap();

        let result = storage
            .insert(&FakeUser::new().with_username("jane").build(), "hash")
            .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn counts_and_lists_oldest_first() {
        let (_db, storage) = setup().await;
        let newer = FakeUser::new().with_created_at(time(2_000)).build();
        let older = FakeUser::new().with_created_at(time(1_000)).build();
        storage.insert(&newer, "hash").await.unwrap();
        storage.insert(&older, "hash").await.unwrap();

        assert_eq!(storage.count().await.unwrap(), 2);
        assert_eq!(storage.list().await.unwrap(), vec![older, newer]);
    }

    #[tokio::test]
    async fn sets_a_role() {
        let (_db, storage) = setup().await;
        let user = FakeUser::new().build();
        storage.insert(&user, "hash").await.unwrap();

        assert!(storage.set_role(user.id, Role::Admin).await.unwrap());
        assert!(!storage.set_role(Uuid::now_v7(), Role::Admin).await.unwrap());
        assert_eq!(
            storage.fetch_by_id(user.id).await.unwrap().unwrap().role,
            Role::Admin
        );
    }

    #[tokio::test]
    async fn deletes_a_user() {
        let (_db, storage) = setup().await;
        let user = FakeUser::new().build();
        storage.insert(&user, "hash").await.unwrap();

        assert!(storage.delete(user.id).await.unwrap());
        assert!(!storage.delete(user.id).await.unwrap());
        assert_eq!(storage.fetch_by_id(user.id).await.unwrap(), None);
    }
}
