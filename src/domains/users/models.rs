use std::fmt;
use std::time::SystemTime;

use uuid::Uuid;
use validator::{Validate, ValidationError};

pub const MIN_USERNAME_CHARS: u64 = 3;
pub const MAX_USERNAME_CHARS: u64 = 32;
/// NIST SP 800-63B's minimum for a password chosen by its user is 8; the
/// store asks for a bit more, since an account can publish scripts.
pub const MIN_PASSWORD_CHARS: u64 = 10;
/// Bounds the hashing work one request can ask for.
pub const MAX_PASSWORD_CHARS: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Admin => "admin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Role::User),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    /// Lowercase.
    pub username: String,
    pub role: Role,
    pub created_at: SystemTime,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

/// Usernames are lowercase ASCII letters, digits, `.`, `_` and `-`, so they
/// read the same everywhere they're shown (a script's author, URLs).
fn validate_username(username: &str) -> Result<(), ValidationError> {
    if username
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        Ok(())
    } else {
        Err(ValidationError::new("charset")
            .with_message("may only contain lowercase letters, digits, '.', '_' and '-'".into()))
    }
}

/// A registration. `username` is lowercased by the service before it's
/// validated.
#[derive(Clone, Validate)]
pub struct Register {
    #[validate(
        length(min = MIN_USERNAME_CHARS, max = MAX_USERNAME_CHARS),
        custom(function = "validate_username")
    )]
    pub username: String,
    #[validate(length(min = MIN_PASSWORD_CHARS, max = MAX_PASSWORD_CHARS))]
    pub password: String,
}

/// Hand-written to keep the password out of logs.
impl fmt::Debug for Register {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Register")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// A login attempt. Only bounded in size: a wrong value is just a failed
/// login.
#[derive(Clone, Validate)]
pub struct Login {
    #[validate(length(max = MAX_USERNAME_CHARS))]
    pub username: String,
    #[validate(length(max = MAX_PASSWORD_CHARS))]
    pub password: String,
}

/// Hand-written to keep the password out of logs.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetRole {
    /// The admin making the change, from its session.
    pub actor_id: Uuid,
    pub user_id: Uuid,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteUser {
    /// The admin deleting, from its session.
    pub actor_id: Uuid,
    pub user_id: Uuid,
}

#[cfg(test)]
pub(crate) struct FakeUser {
    user: User,
}

#[cfg(test)]
impl FakeUser {
    pub(crate) fn new() -> Self {
        Self {
            user: User {
                id: Uuid::now_v7(),
                username: crate::testing::random_username(),
                role: Role::User,
                created_at: crate::testing::time(1_700_000_000),
            },
        }
    }

    pub(crate) fn with_id(mut self, id: Uuid) -> Self {
        self.user.id = id;
        self
    }

    pub(crate) fn with_username(mut self, username: impl Into<String>) -> Self {
        self.user.username = username.into();
        self
    }

    pub(crate) fn with_role(mut self, role: Role) -> Self {
        self.user.role = role;
        self
    }

    pub(crate) fn with_created_at(mut self, at: SystemTime) -> Self {
        self.user.created_at = at;
        self
    }

    pub(crate) fn build(self) -> User {
        self.user
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register(username: &str, password: &str) -> Register {
        Register {
            username: username.to_string(),
            password: password.to_string(),
        }
    }

    #[test]
    fn accepts_a_valid_registration() {
        assert!(register("jane.doe-42_x", "long enough!").validate().is_ok());
    }

    #[test]
    fn rejects_bad_usernames() {
        for username in ["ab", "Jane", "jane doe", "jané", &"a".repeat(33)] {
            assert!(
                register(username, "long enough!").validate().is_err(),
                "{username:?} was accepted"
            );
        }
    }

    #[test]
    fn rejects_short_and_huge_passwords() {
        assert!(register("jane", "too short").validate().is_err());
        assert!(register("jane", &"x".repeat(257)).validate().is_err());
    }

    #[test]
    fn debug_never_shows_passwords() {
        let shown = format!(
            "{:?} {:?}",
            register("jane", "hunter2hunter2"),
            Login {
                username: "jane".to_string(),
                password: "hunter2hunter2".to_string(),
            }
        );

        assert!(!shown.contains("hunter2"));
    }

    #[test]
    fn roles_round_trip() {
        for role in [Role::User, Role::Admin] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::parse("root"), None);
    }
}
