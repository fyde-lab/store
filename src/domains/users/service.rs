use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;
use validator::Validate;

use super::storage_postgres::UsersStorage;
use super::{DeleteUser, Login, Register, Result, Role, SetRole, User, UsersError, UsersService};
use crate::domains::api_tokens::ApiTokensService;
use crate::domains::scripts::ScriptsService;
use crate::domains::sessions::SessionsService;
use crate::tools::clock::ClockProvider;
use crate::tools::password::PasswordHasher;
use crate::tools::transactor::Transactor;
use crate::tools::uuid::UuidProvider;
use crate::tools::validation;

pub struct DefaultUsersService {
    storage: Arc<dyn UsersStorage>,
    sessions: Arc<dyn SessionsService>,
    api_tokens: Arc<dyn ApiTokensService>,
    scripts: Arc<dyn ScriptsService>,
    passwords: Arc<dyn PasswordHasher>,
    transactor: Arc<dyn Transactor>,
    uuids: Arc<dyn UuidProvider>,
    clock: Arc<dyn ClockProvider>,
}

impl DefaultUsersService {
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per injected dependency"
    )]
    pub fn new(
        storage: Arc<dyn UsersStorage>,
        sessions: Arc<dyn SessionsService>,
        api_tokens: Arc<dyn ApiTokensService>,
        scripts: Arc<dyn ScriptsService>,
        passwords: Arc<dyn PasswordHasher>,
        transactor: Arc<dyn Transactor>,
        uuids: Arc<dyn UuidProvider>,
        clock: Arc<dyn ClockProvider>,
    ) -> Self {
        Self {
            storage,
            sessions,
            api_tokens,
            scripts,
            passwords,
            transactor,
            uuids,
            clock,
        }
    }
}

fn validate(input: &impl Validate) -> Result<()> {
    input
        .validate()
        .map_err(|errors| UsersError::InvalidInput(validation::describe(&errors)))
}

/// Usernames are compared case-insensitively, and only `trim` is forgiven:
/// the rest must already be valid.
fn normalize_username(username: &str) -> String {
    username.trim().to_lowercase()
}

#[async_trait]
impl UsersService for DefaultUsersService {
    async fn register(&self, input: Register) -> Result<User> {
        let input = Register {
            username: normalize_username(&input.username),
            password: input.password,
        };
        validate(&input)?;

        // Hashed before the unit of work, which serializes every other one:
        // it would hold them all for the whole hash otherwise.
        let hash = self.passwords.hash(input.password).await?;
        let id = self.uuids.generate();
        let created_at = self.clock.now();
        let username = input.username;

        self.transactor
            .transaction(async {
                if self
                    .storage
                    .fetch_with_hash_by_username(&username)
                    .await?
                    .is_some()
                {
                    return Err(UsersError::UsernameTaken);
                }
                // Units of work are serialized, so two first registrations
                // can't both see an empty table.
                let role = if self.storage.count().await? == 0 {
                    Role::Admin
                } else {
                    Role::User
                };
                let user = User {
                    id,
                    username: username.clone(),
                    role,
                    created_at,
                };
                self.storage.insert(&user, &hash).await?;
                Ok(user)
            })
            .await
    }

    async fn authenticate(&self, input: Login) -> Result<User> {
        validate(&input).map_err(|_| UsersError::InvalidCredentials)?;
        let found = self
            .storage
            .fetch_with_hash_by_username(&normalize_username(&input.username))
            .await?;
        let (user, hash) = match found {
            Some((user, hash)) => (Some(user), Some(hash)),
            None => (None, None),
        };
        // Verified even for an unknown username (against a dummy hash), so
        // the answer takes as long and doesn't tell usernames apart.
        let matches = self.passwords.verify(input.password, hash).await?;
        match user {
            Some(user) if matches => Ok(user),
            _ => Err(UsersError::InvalidCredentials),
        }
    }

    async fn fetch(&self, id: Uuid) -> Result<Option<User>> {
        self.storage.fetch_by_id(id).await
    }

    async fn find_by_username(&self, username: &str) -> Result<Option<User>> {
        Ok(self
            .storage
            .fetch_with_hash_by_username(&normalize_username(username))
            .await?
            .map(|(user, _)| user))
    }

    async fn list(&self) -> Result<Vec<User>> {
        self.storage.list().await
    }

    async fn set_role(&self, input: SetRole) -> Result<()> {
        if input.actor_id == input.user_id {
            return Err(UsersError::NotAllowed(
                "you can't change your own role".to_string(),
            ));
        }
        if !self.storage.set_role(input.user_id, input.role).await? {
            return Err(UsersError::NotFound);
        }
        Ok(())
    }

    async fn delete(&self, input: DeleteUser) -> Result<()> {
        if input.actor_id == input.user_id {
            return Err(UsersError::NotAllowed(
                "you can't delete your own account".to_string(),
            ));
        }
        self.transactor
            .transaction(async {
                self.sessions.delete_all_for_user(input.user_id).await?;
                self.api_tokens.delete_all_for_user(input.user_id).await?;
                // Its scripts stay available: the deleting admin takes them
                // over.
                self.scripts
                    .transfer_ownership(input.user_id, input.actor_id)
                    .await?;
                if !self.storage.delete(input.user_id).await? {
                    return Err(UsersError::NotFound);
                }
                Ok(())
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use mockall::predicate::eq;

    use super::*;
    use crate::domains::api_tokens::MockApiTokensService;
    use crate::domains::scripts::MockScriptsService;
    use crate::domains::sessions::MockSessionsService;
    use crate::domains::users::FakeUser;
    use crate::domains::users::storage_postgres::MockUsersStorage;
    use crate::testing::time;
    use crate::tools::clock::MockClockProvider;
    use crate::tools::password::MockPasswordHasher;
    use crate::tools::transactor::FakeTransactor;
    use crate::tools::uuid::MockUuidProvider;

    struct Mocks {
        storage: MockUsersStorage,
        sessions: MockSessionsService,
        api_tokens: MockApiTokensService,
        scripts: MockScriptsService,
        passwords: MockPasswordHasher,
        uuids: MockUuidProvider,
        clock: MockClockProvider,
    }

    impl Mocks {
        fn new() -> Self {
            Self {
                storage: MockUsersStorage::new(),
                sessions: MockSessionsService::new(),
                api_tokens: MockApiTokensService::new(),
                scripts: MockScriptsService::new(),
                passwords: MockPasswordHasher::new(),
                uuids: MockUuidProvider::new(),
                clock: MockClockProvider::new(),
            }
        }

        fn service(self, transactor: Arc<FakeTransactor>) -> DefaultUsersService {
            DefaultUsersService::new(
                Arc::new(self.storage),
                Arc::new(self.sessions),
                Arc::new(self.api_tokens),
                Arc::new(self.scripts),
                Arc::new(self.passwords),
                transactor,
                Arc::new(self.uuids),
                Arc::new(self.clock),
            )
        }
    }

    fn register(username: &str) -> Register {
        Register {
            username: username.to_string(),
            password: "a long password".to_string(),
        }
    }

    /// Mocks set up for registering `jane` when `existing` users exist.
    fn registration(existing: u64, id: Uuid) -> Mocks {
        let mut mocks = Mocks::new();
        mocks
            .passwords
            .expect_hash()
            .with(eq("a long password".to_string()))
            .times(1)
            .returning(|_| Ok("hash".to_string()));
        mocks.uuids.expect_generate().return_const(id);
        mocks.clock.expect_now().return_const(time(1_000));
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .with(eq("jane"))
            .times(1)
            .returning(|_| Ok(None));
        mocks
            .storage
            .expect_count()
            .times(1)
            .returning(move || Ok(existing));
        mocks
    }

    #[tokio::test]
    async fn the_first_user_to_register_is_an_admin() {
        let id = Uuid::now_v7();
        let mut mocks = registration(0, id);
        let expected = FakeUser::new()
            .with_id(id)
            .with_username("jane")
            .with_role(Role::Admin)
            .with_created_at(time(1_000))
            .build();
        mocks
            .storage
            .expect_insert()
            .with(eq(expected.clone()), eq("hash"))
            .times(1)
            .returning(|_, _| Ok(()));
        let transactor = Arc::new(FakeTransactor::new());

        let user = mocks
            .service(transactor.clone())
            .register(register("  Jane "))
            .await
            .unwrap();

        assert_eq!(user, expected);
        assert_eq!(transactor.commits(), 1);
    }

    #[tokio::test]
    async fn later_users_are_plain_users() {
        let id = Uuid::now_v7();
        let mut mocks = registration(1, id);
        mocks
            .storage
            .expect_insert()
            .withf(|user, _| user.role == Role::User)
            .times(1)
            .returning(|_, _| Ok(()));

        let user = mocks
            .service(Arc::new(FakeTransactor::new()))
            .register(register("jane"))
            .await
            .unwrap();

        assert_eq!(user.role, Role::User);
    }

    #[tokio::test]
    async fn a_taken_username_is_refused() {
        let mut mocks = Mocks::new();
        mocks
            .passwords
            .expect_hash()
            .returning(|_| Ok("hash".to_string()));
        mocks.uuids.expect_generate().return_const(Uuid::now_v7());
        mocks.clock.expect_now().return_const(time(1_000));
        let existing = FakeUser::new().with_username("jane").build();
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .with(eq("jane"))
            .returning(move |_| Ok(Some((existing.clone(), "hash".to_string()))));
        let transactor = Arc::new(FakeTransactor::new());

        let err = mocks
            .service(transactor.clone())
            .register(register("JANE"))
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::UsernameTaken));
        assert_eq!(transactor.rollbacks(), 1);
    }

    #[tokio::test]
    async fn an_invalid_registration_is_refused_before_hashing() {
        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .register(Register {
                username: "j".to_string(),
                password: "short".to_string(),
            })
            .await
            .unwrap_err();

        match err {
            UsersError::InvalidInput(message) => {
                assert!(message.contains("username"), "{message}");
                assert!(message.contains("password"), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    fn login(username: &str, password: &str) -> Login {
        Login {
            username: username.to_string(),
            password: password.to_string(),
        }
    }

    #[tokio::test]
    async fn authenticate_returns_the_user_on_the_right_password() {
        let user = FakeUser::new().with_username("jane").build();
        let mut mocks = Mocks::new();
        let found = user.clone();
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .with(eq("jane"))
            .returning(move |_| Ok(Some((found.clone(), "hash".to_string()))));
        mocks
            .passwords
            .expect_verify()
            .with(eq("pw".to_string()), eq(Some("hash".to_string())))
            .times(1)
            .returning(|_, _| Ok(true));

        let authenticated = mocks
            .service(Arc::new(FakeTransactor::new()))
            .authenticate(login("Jane", "pw"))
            .await
            .unwrap();

        assert_eq!(authenticated, user);
    }

    #[tokio::test]
    async fn authenticate_refuses_a_wrong_password() {
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .returning(|_| Ok(Some((FakeUser::new().build(), "hash".to_string()))));
        mocks.passwords.expect_verify().returning(|_, _| Ok(false));

        let err = mocks
            .service(Arc::new(FakeTransactor::new()))
            .authenticate(login("jane", "pw"))
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::InvalidCredentials));
    }

    #[tokio::test]
    async fn authenticate_still_verifies_for_an_unknown_user() {
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .returning(|_| Ok(None));
        mocks
            .passwords
            .expect_verify()
            .with(eq("pw".to_string()), eq(None))
            .times(1)
            .returning(|_, _| Ok(false));

        let err = mocks
            .service(Arc::new(FakeTransactor::new()))
            .authenticate(login("nobody", "pw"))
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::InvalidCredentials));
    }

    #[tokio::test]
    async fn find_by_username_ignores_case_and_drops_the_hash() {
        let user = FakeUser::new().with_username("jane").build();
        let mut mocks = Mocks::new();
        let found = user.clone();
        mocks
            .storage
            .expect_fetch_with_hash_by_username()
            .with(eq("jane"))
            .returning(move |_| Ok(Some((found.clone(), "hash".to_string()))));

        let found = mocks
            .service(Arc::new(FakeTransactor::new()))
            .find_by_username("Jane")
            .await
            .unwrap();

        assert_eq!(found, Some(user));
    }

    #[tokio::test]
    async fn set_role_refuses_the_actor_itself() {
        let id = Uuid::now_v7();

        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .set_role(SetRole {
                actor_id: id,
                user_id: id,
                role: Role::User,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::NotAllowed(_)));
    }

    #[tokio::test]
    async fn set_role_sets_it_or_reports_an_unknown_user() {
        let user_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_set_role()
            .with(eq(user_id), eq(Role::Admin))
            .times(1)
            .returning(|_, _| Ok(false));

        let err = mocks
            .service(Arc::new(FakeTransactor::new()))
            .set_role(SetRole {
                actor_id: Uuid::now_v7(),
                user_id,
                role: Role::Admin,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::NotFound));
    }

    #[tokio::test]
    async fn delete_refuses_the_actor_itself() {
        let id = Uuid::now_v7();

        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .delete(DeleteUser {
                actor_id: id,
                user_id: id,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::NotAllowed(_)));
    }

    #[tokio::test]
    async fn delete_removes_the_sessions_hands_the_scripts_over_then_removes_the_user() {
        let user_id = Uuid::now_v7();
        let actor_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        let mut sequence = mockall::Sequence::new();
        mocks
            .sessions
            .expect_delete_all_for_user()
            .with(eq(user_id))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Ok(2));
        mocks
            .api_tokens
            .expect_delete_all_for_user()
            .with(eq(user_id))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Ok(1));
        mocks
            .scripts
            .expect_transfer_ownership()
            .with(eq(user_id), eq(actor_id))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_, _| Ok(1));
        mocks
            .storage
            .expect_delete()
            .with(eq(user_id))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Ok(true));
        let transactor = Arc::new(FakeTransactor::new());

        mocks
            .service(transactor.clone())
            .delete(DeleteUser { actor_id, user_id })
            .await
            .unwrap();

        assert_eq!(transactor.commits(), 1);
    }

    #[tokio::test]
    async fn deleting_an_unknown_user_rolls_back() {
        let mut mocks = Mocks::new();
        mocks
            .sessions
            .expect_delete_all_for_user()
            .returning(|_| Ok(0));
        mocks
            .api_tokens
            .expect_delete_all_for_user()
            .returning(|_| Ok(0));
        mocks
            .scripts
            .expect_transfer_ownership()
            .returning(|_, _| Ok(0));
        mocks.storage.expect_delete().returning(|_| Ok(false));
        let transactor = Arc::new(FakeTransactor::new());

        let err = mocks
            .service(transactor.clone())
            .delete(DeleteUser {
                actor_id: Uuid::now_v7(),
                user_id: Uuid::now_v7(),
            })
            .await
            .unwrap_err();

        assert!(matches!(err, UsersError::NotFound));
        assert_eq!(transactor.rollbacks(), 1);
    }
}
