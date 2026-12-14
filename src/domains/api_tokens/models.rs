use std::fmt;
use std::time::SystemTime;

use uuid::Uuid;
use validator::Validate;

/// The longest name a token can have.
pub const MAX_API_TOKEN_NAME_LEN: u64 = 64;

/// The most tokens a user can have at once.
pub const MAX_API_TOKENS: u64 = 20;

/// A token as stored: `token_digest` is its SHA-256, never the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub token_digest: String,
    pub created_at: SystemTime,
    pub last_used_at: Option<SystemTime>,
}

/// Input to [`super::ApiTokensService::create`].
#[derive(Debug, Clone, PartialEq, Eq, Validate)]
pub struct CreateApiToken {
    pub user_id: Uuid,
    #[validate(length(min = 1, max = MAX_API_TOKEN_NAME_LEN))]
    pub name: String,
}

/// A token just created, with the token to hand to its user.
#[derive(Clone, PartialEq, Eq)]
pub struct NewApiToken {
    pub api_token: ApiToken,
    pub token: String,
}

/// Hand-written to keep the token out of logs.
impl fmt::Debug for NewApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewApiToken")
            .field("api_token", &self.api_token)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
pub(crate) struct FakeApiToken {
    api_token: ApiToken,
}

#[cfg(test)]
impl FakeApiToken {
    pub(crate) fn new() -> Self {
        Self {
            api_token: ApiToken {
                id: Uuid::now_v7(),
                user_id: Uuid::now_v7(),
                name: "publish".to_string(),
                token_digest: crate::testing::random_hex(),
                created_at: crate::testing::time(1_700_000_000),
                last_used_at: None,
            },
        }
    }

    pub(crate) fn with_user_id(mut self, user_id: Uuid) -> Self {
        self.api_token.user_id = user_id;
        self
    }

    pub(crate) fn with_token_digest(mut self, digest: impl Into<String>) -> Self {
        self.api_token.token_digest = digest.into();
        self
    }

    pub(crate) fn with_created_at(mut self, at: SystemTime) -> Self {
        self.api_token.created_at = at;
        self
    }

    pub(crate) fn build(self) -> ApiToken {
        self.api_token
    }
}
