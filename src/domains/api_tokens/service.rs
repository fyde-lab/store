use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;
use validator::Validate;

use super::storage_postgres::ApiTokensStorage;
use super::{
    ApiToken, ApiTokensError, ApiTokensService, CreateApiToken, MAX_API_TOKENS, NewApiToken, Result,
};
use crate::domains::sessions::token_digest;
use crate::tools::clock::ClockProvider;
use crate::tools::token::TokenProvider;
use crate::tools::transactor::Transactor;
use crate::tools::uuid::UuidProvider;
use crate::tools::validation;

/// What every API token starts with, so one pasted where it shouldn't be
/// (a log, a commit) is recognizable, and never mistaken for a session's.
pub const API_TOKEN_PREFIX: &str = "fst_";

pub struct DefaultApiTokensService {
    storage: Arc<dyn ApiTokensStorage>,
    tokens: Arc<dyn TokenProvider>,
    uuids: Arc<dyn UuidProvider>,
    clock: Arc<dyn ClockProvider>,
    transactor: Arc<dyn Transactor>,
}

impl DefaultApiTokensService {
    pub fn new(
        storage: Arc<dyn ApiTokensStorage>,
        tokens: Arc<dyn TokenProvider>,
        uuids: Arc<dyn UuidProvider>,
        clock: Arc<dyn ClockProvider>,
        transactor: Arc<dyn Transactor>,
    ) -> Self {
        Self {
            storage,
            tokens,
            uuids,
            clock,
            transactor,
        }
    }
}

#[async_trait]
impl ApiTokensService for DefaultApiTokensService {
    async fn create(&self, input: CreateApiToken) -> Result<NewApiToken> {
        let input = CreateApiToken {
            name: input.name.trim().to_string(),
            ..input
        };
        input
            .validate()
            .map_err(|errors| ApiTokensError::InvalidInput(validation::describe(&errors)))?;

        let token = format!("{API_TOKEN_PREFIX}{}", self.tokens.generate());
        let api_token = ApiToken {
            id: self.uuids.generate(),
            user_id: input.user_id,
            name: input.name,
            token_digest: token_digest(&token),
            created_at: self.clock.now(),
            last_used_at: None,
        };
        // Count-check-insert in one unit of work, so two concurrent creates
        // can't both pass the limit.
        self.transactor
            .transaction(async {
                if self.storage.count_for_user(input.user_id).await? >= MAX_API_TOKENS {
                    return Err(ApiTokensError::LimitReached(format!(
                        "you already have {MAX_API_TOKENS} tokens: revoke one first"
                    )));
                }
                self.storage.insert(&api_token).await
            })
            .await?;
        Ok(NewApiToken { api_token, token })
    }

    async fn list(&self, user_id: Uuid) -> Result<Vec<ApiToken>> {
        self.storage.list_for_user(user_id).await
    }

    async fn authenticate(&self, token: &str) -> Result<Option<ApiToken>> {
        if !token.starts_with(API_TOKEN_PREFIX) {
            return Ok(None);
        }
        let digest = token_digest(token);
        let Some(api_token) = self.storage.fetch_by_token_digest(&digest).await? else {
            return Ok(None);
        };
        let now = self.clock.now();
        self.storage.set_last_used(api_token.id, now).await?;
        Ok(Some(ApiToken {
            last_used_at: Some(now),
            ..api_token
        }))
    }

    async fn revoke(&self, user_id: Uuid, token_id: Uuid) -> Result<()> {
        if self.storage.delete(user_id, token_id).await? {
            Ok(())
        } else {
            Err(ApiTokensError::NotFound)
        }
    }

    async fn delete_all_for_user(&self, user_id: Uuid) -> Result<u64> {
        self.storage.delete_by_user(user_id).await
    }
}

#[cfg(test)]
mod tests {
    use mockall::predicate::eq;

    use super::*;
    use crate::domains::api_tokens::FakeApiToken;
    use crate::domains::api_tokens::storage_postgres::MockApiTokensStorage;
    use crate::testing::time;
    use crate::tools::clock::MockClockProvider;
    use crate::tools::token::MockTokenProvider;
    use crate::tools::transactor::FakeTransactor;
    use crate::tools::uuid::MockUuidProvider;

    fn service(
        storage: MockApiTokensStorage,
        tokens: MockTokenProvider,
        uuids: MockUuidProvider,
        clock: MockClockProvider,
        transactor: Arc<FakeTransactor>,
    ) -> DefaultApiTokensService {
        DefaultApiTokensService::new(
            Arc::new(storage),
            Arc::new(tokens),
            Arc::new(uuids),
            Arc::new(clock),
            transactor,
        )
    }

    fn clock_at(secs: u64) -> MockClockProvider {
        let mut clock = MockClockProvider::new();
        clock.expect_now().return_const(time(secs));
        clock
    }

    #[tokio::test]
    async fn creates_a_prefixed_token_storing_only_its_digest() {
        // Init
        let mut storage = MockApiTokensStorage::new();
        let mut tokens = MockTokenProvider::new();
        let mut uuids = MockUuidProvider::new();
        let transactor = Arc::new(FakeTransactor::new());
        let (user_id, id) = (Uuid::now_v7(), Uuid::now_v7());

        // Mocks
        tokens.expect_generate().return_const("abc".to_string());
        uuids.expect_generate().return_const(id);
        storage
            .expect_count_for_user()
            .with(eq(user_id))
            .return_once(|_| Ok(MAX_API_TOKENS - 1));
        let expected = ApiToken {
            id,
            user_id,
            name: "publish".to_string(),
            token_digest: token_digest("fst_abc"),
            created_at: time(1_700_000_000),
            last_used_at: None,
        };
        storage
            .expect_insert()
            .with(eq(expected.clone()))
            .times(1)
            .return_once(|_| Ok(()));

        // Run
        let created = service(
            storage,
            tokens,
            uuids,
            clock_at(1_700_000_000),
            transactor.clone(),
        )
        .create(CreateApiToken {
            user_id,
            name: "  publish ".to_string(),
        })
        .await
        .unwrap();

        // Asserts
        assert_eq!(created.token, "fst_abc");
        assert_eq!(created.api_token, expected);
        assert_eq!(transactor.commits(), 1);
        assert!(!format!("{created:?}").contains("fst_abc"));
    }

    #[tokio::test]
    async fn refuses_a_blank_name() {
        let mut tokens = MockTokenProvider::new();
        tokens.expect_generate().never();

        let err = service(
            MockApiTokensStorage::new(),
            tokens,
            MockUuidProvider::new(),
            MockClockProvider::new(),
            Arc::new(FakeTransactor::new()),
        )
        .create(CreateApiToken {
            user_id: Uuid::now_v7(),
            name: "   ".to_string(),
        })
        .await
        .unwrap_err();

        assert!(matches!(err, ApiTokensError::InvalidInput(_)), "{err:?}");
    }

    #[tokio::test]
    async fn refuses_a_token_past_the_limit() {
        // Init
        let mut storage = MockApiTokensStorage::new();
        let mut tokens = MockTokenProvider::new();
        let mut uuids = MockUuidProvider::new();
        let transactor = Arc::new(FakeTransactor::new());

        // Mocks
        tokens.expect_generate().return_const("abc".to_string());
        uuids.expect_generate().return_const(Uuid::now_v7());
        storage
            .expect_count_for_user()
            .return_once(|_| Ok(MAX_API_TOKENS));
        storage.expect_insert().never();

        // Run
        let err = service(storage, tokens, uuids, clock_at(1), transactor.clone())
            .create(CreateApiToken {
                user_id: Uuid::now_v7(),
                name: "publish".to_string(),
            })
            .await
            .unwrap_err();

        // Asserts
        assert!(matches!(err, ApiTokensError::LimitReached(_)), "{err:?}");
        assert_eq!(transactor.rollbacks(), 1);
    }

    #[tokio::test]
    async fn authenticates_a_token_and_records_its_use() {
        // Init
        let mut storage = MockApiTokensStorage::new();
        let stored = FakeApiToken::new()
            .with_token_digest(token_digest("fst_abc"))
            .build();
        let id = stored.id;

        // Mocks
        let returned = stored.clone();
        storage
            .expect_fetch_by_token_digest()
            .with(eq(token_digest("fst_abc")))
            .return_once(move |_| Ok(Some(returned)));
        storage
            .expect_set_last_used()
            .with(eq(id), eq(time(1_800_000_000)))
            .times(1)
            .return_once(|_, _| Ok(()));

        // Run
        let authenticated = service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            clock_at(1_800_000_000),
            Arc::new(FakeTransactor::new()),
        )
        .authenticate("fst_abc")
        .await
        .unwrap();

        // Asserts
        assert_eq!(
            authenticated,
            Some(ApiToken {
                last_used_at: Some(time(1_800_000_000)),
                ..stored
            })
        );
    }

    #[tokio::test]
    async fn a_value_without_the_prefix_is_never_looked_up() {
        let mut storage = MockApiTokensStorage::new();
        storage.expect_fetch_by_token_digest().never();

        let authenticated = service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
            Arc::new(FakeTransactor::new()),
        )
        .authenticate("abc")
        .await
        .unwrap();

        assert_eq!(authenticated, None);
    }

    #[tokio::test]
    async fn revoking_another_users_token_is_not_found() {
        let mut storage = MockApiTokensStorage::new();
        storage.expect_delete().return_once(|_, _| Ok(false));

        let err = service(
            storage,
            MockTokenProvider::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
            Arc::new(FakeTransactor::new()),
        )
        .revoke(Uuid::now_v7(), Uuid::now_v7())
        .await
        .unwrap_err();

        assert!(matches!(err, ApiTokensError::NotFound), "{err:?}");
    }
}
