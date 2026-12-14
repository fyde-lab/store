//! Helpers for the `Fake*` fixture builders and tests.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use uuid::Uuid;

/// `secs` seconds after the epoch.
pub(crate) fn time(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

/// A random 32-character hex string, for fields that must be unique.
pub(crate) fn random_hex() -> String {
    Uuid::new_v4().simple().to_string()
}

/// A random lowercase username, unique enough for one test database.
pub(crate) fn random_username() -> String {
    format!("user-{}", &random_hex()[..12])
}
