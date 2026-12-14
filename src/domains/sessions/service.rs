use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::storage_postgres::SessionsStorage;
use super::{NewSession, Result, Session, SessionsService};
use crate::tools::clock::ClockProvider;
use crate::tools::token::TokenProvider;
use crate::tools::uuid::UuidProvider;

/// How long a session lasts after its login: logging in again is the only
/// way to extend it.
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The hex-encoded SHA-256 of `token`, which is all the database keeps of
/// it.
pub fn token_digest(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub struct DefaultSessionsService {
    storage: Arc<dyn SessionsStorage>,
    tokens: Arc<dyn TokenProvider>,
    uuids: Arc<dyn UuidProvider>,
    clock: Arc<dyn ClockProvider>,
}

impl DefaultSessionsService {
    pub fn new(
        storage: Arc<dyn SessionsStorage>,
        tokens: Arc<dyn TokenProvider>,
        uuids: Arc<dyn UuidProvider>,
        clock: Arc<dyn ClockProvider>,
    ) -> Self {
        Self {
            storage,
            tokens,
            uuids,
            clock,
        }
    }
}

#[async_trait]
impl SessionsService for DefaultSessionsService {
    async fn create(&self, user_id: Uuid) -> Result<NewSession> {
        let token = self.tokens.generate();
        let now = self.clock.now();
        let session = Session {
            id: self.uuids.generate(),
            user_id,
            token_digest: token_digest(&token),
            created_at: now,
            expires_at: now + SESSION_TTL,
        };
        self.storage.insert(&session).await?;
        Ok(NewSession { session, token })
    }

    async fn authenticate(&self, token: &str) -> Result<Option<Session>> {
        if token.is_empty() {
            return Ok(None);
        }
        self.storage
            .fetch_by_token_digest(&token_digest(token), self.clock.now())
            .await
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        self.storage
            .delete_by_token_digest(&token_digest(token))
            .await?;
        Ok(())
    }

    async fn delete_all_for_user(&self, user_id: Uuid) -> Result<u64> {
        self.storage.delete_by_user(user_id).await
    }
}

#[cfg(test)]
mod tests {
    use mockall::predicate::eq;

    use super::*;
    use crate::domains::sessions::FakeSession;
    use crate::domains::sessions::storage_postgres::MockSessionsStorage;
    use crate::testing::time;
    use crate::tools::clock::MockClockProvider;
    use crate::tools::token::MockTokenProvider;
    use crate::tools::uuid::MockUuidProvider;

    fn service(
        storage: MockSessionsStorage,
        tokens: MockTokenProvider,
        uuids: MockUuidProvider,
        clock: MockClockProvider,
    ) -> DefaultSessionsService {
        DefaultSessionsService::new(
            Arc::new(storage),
            Arc::new(tokens),
            Arc::new(uuids),
            Arc::new(clock),
        )
    }

    #[test]
    fn the_digest_is_the_tokens_hex_sha256() {
        assert_eq!(
            token_digest("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn create_stores_the_digest_and_returns_the_token() {
        let id = Uuid::now_v7();
        let user_id = Uuid::now_v7();
        let now = time(1_000);
        let mut tokens = MockTokenProvider::new();
        tokens.expect_generate().return_const("secret".to_string());
        let mut uuids = MockUuidProvider::new();
        uuids.expect_generate().return_const(id);
        let mut clock = MockClockProvider::new();
        clock.expect_now().return_const(now);
        let expected = Session {
            id,
            user_id,
            token_digest: token_digest("secret"),
            created_at: now,
            expires_at: now + SESSION_TTL,
        };
        let mut storage = MockSessionsStorage::new();
        storage
            .expect_insert()
            .with(eq(expected.clone()))
            .times(1)
            .returning(|_| Ok(()));

        let created = service(storage, tokens, uuids, clock)
            .create(user_id)
            .await
            .unwrap();

        assert_eq!(created.token, "secret");
        assert_eq!(created.session, expected);
    }

    #[tokio::test]
    async fn authenticate_looks_the_digest_up_as_of_now() {
        let now = time(1_000);
        let session = FakeSession::new().build();
        let mut clock = MockClockProvider::new();
        clock.expect_now().return_const(now);
        let mut storage = MockSessionsStorage::new();
        let returned = session.clone();
        storage
            .expect_fetch_by_token_digest()
            .with(eq(token_digest("secret")), eq(now))
            .times(1)
            .returning(move |_, _| Ok(Some(returned.clone())));

        let found = service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            clock,
        )
        .authenticate("secret")
        .await
        .unwrap();

        assert_eq!(found, Some(session));
    }

    #[tokio::test]
    async fn an_empty_token_is_never_looked_up() {
        let found = service(
            MockSessionsStorage::new(),
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
        )
        .authenticate("")
        .await
        .unwrap();

        assert_eq!(found, None);
    }

    #[tokio::test]
    async fn revoke_deletes_by_digest() {
        let mut storage = MockSessionsStorage::new();
        storage
            .expect_delete_by_token_digest()
            .with(eq(token_digest("secret")))
            .times(1)
            .returning(|_| Ok(false));

        service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
        )
        .revoke("secret")
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn delete_all_for_user_deletes_by_user() {
        let user_id = Uuid::now_v7();
        let mut storage = MockSessionsStorage::new();
        storage
            .expect_delete_by_user()
            .with(eq(user_id))
            .times(1)
            .returning(|_| Ok(3));

        let deleted = service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
        )
        .delete_all_for_user(user_id)
        .await
        .unwrap();

        assert_eq!(deleted, 3);
    }
}
