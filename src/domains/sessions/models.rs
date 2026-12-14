use std::fmt;
use std::time::SystemTime;

use uuid::Uuid;

/// A session as stored: `token_digest` is its token's SHA-256, never the
/// token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: Uuid,
    pub user_id: Uuid,
    pub token_digest: String,
    pub created_at: SystemTime,
    pub expires_at: SystemTime,
}

/// A session just opened, with the token to hand to its user.
#[derive(Clone, PartialEq, Eq)]
pub struct NewSession {
    pub session: Session,
    pub token: String,
}

/// Hand-written to keep the token out of logs.
impl fmt::Debug for NewSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewSession")
            .field("session", &self.session)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
pub(crate) struct FakeSession {
    session: Session,
}

#[cfg(test)]
impl FakeSession {
    pub(crate) fn new() -> Self {
        let now = crate::testing::time(1_700_000_000);
        Self {
            session: Session {
                id: Uuid::now_v7(),
                user_id: Uuid::now_v7(),
                token_digest: crate::testing::random_hex(),
                created_at: now,
                expires_at: now + super::SESSION_TTL,
            },
        }
    }

    pub(crate) fn with_user_id(mut self, user_id: Uuid) -> Self {
        self.session.user_id = user_id;
        self
    }

    pub(crate) fn with_token_digest(mut self, digest: impl Into<String>) -> Self {
        self.session.token_digest = digest.into();
        self
    }

    pub(crate) fn with_expires_at(mut self, at: SystemTime) -> Self {
        self.session.expires_at = at;
        self
    }

    pub(crate) fn build(self) -> Session {
        self.session
    }
}
