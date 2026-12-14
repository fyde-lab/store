//! The one-shot copy of fyde-server's scripts and icons into the store, run
//! once when the server starts reading from the store
//! (`fyde-store import-from-server`).
//!
//! Ids and version numbers are kept: fyde users' installations and
//! enabled scripts refer to scripts by id, and clients upgrade an
//! installation when its version grows. Public scripts are imported
//! approved, private ones pending review. Everything is owned by one admin
//! of the store, who becomes the reviewer of record. Running it again skips
//! what's already here.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::Services;
use crate::domains::icons::{Icon, IconsService};
use crate::domains::scripts::{ImportScript, ScriptContent, ScriptParameter, ScriptsService};
use crate::domains::users::UsersService;
use crate::tools::time::from_unix_secs;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub icons: u64,
    pub scripts_imported: u64,
    /// Already in the store, from an earlier run.
    pub scripts_skipped: u64,
}

#[derive(Debug, thiserror::Error)]
#[error("import failed: {0}")]
pub struct ImportError(String);

/// fyde-server's `scripts.settings` JSON.
#[derive(Deserialize)]
struct Settings {
    #[serde(default)]
    parameters: Parameters,
    #[serde(default)]
    allowed_domains: Vec<String>,
}

/// Rows written before parameters were keyed by name hold a list, which
/// carries no names: read as no parameters, like the server does.
#[derive(Deserialize)]
#[serde(untagged)]
enum Parameters {
    Keyed(BTreeMap<String, ScriptParameter>),
    Legacy(#[allow(dead_code, reason = "only its shape matters")] Vec<serde::de::IgnoredAny>),
}

impl Default for Parameters {
    fn default() -> Self {
        Parameters::Keyed(BTreeMap::new())
    }
}

fn err(context: &str) -> impl Fn(sqlx::Error) -> ImportError + '_ {
    move |error| ImportError(format!("{context}: {error}"))
}

pub(crate) async fn run(
    services: &Services,
    server: &PgPool,
    owner: &str,
) -> Result<Report, ImportError> {
    let owner = services
        .users
        .find_by_username(owner)
        .await
        .map_err(|error| ImportError(error.to_string()))?
        .ok_or_else(|| ImportError(format!("no store user named {owner:?}")))?;
    if !owner.is_admin() {
        return Err(ImportError(format!(
            "{} isn't an admin of the store",
            owner.username
        )));
    }

    let mut report = Report::default();
    // The server's icon ids, mapped to the store's (the same, unless the
    // store already had the same image under another id).
    let mut icon_ids = HashMap::new();
    let icons = sqlx::query("SELECT id, content, created_at FROM icons ORDER BY id")
        .fetch_all(server)
        .await
        .map_err(err("failed to read the server's icons"))?;
    for row in icons {
        let read = err("failed to read an icon");
        let id: Uuid = row.try_get("id").map_err(&read)?;
        let stored = services
            .icons
            .import(Icon {
                id,
                content: row.try_get("content").map_err(&read)?,
                checksum: String::new(),
                created_at: from_unix_secs(row.try_get("created_at").map_err(&read)?),
            })
            .await
            .map_err(|error| ImportError(format!("icon {id}: {error}")))?;
        icon_ids.insert(id, stored);
        report.icons += 1;
    }

    let scripts = sqlx::query(
        "SELECT id, name, description, short_description, is_public, icon_id, version, script, \
         settings, last_updated, type, uses_browser FROM scripts ORDER BY id",
    )
    .fetch_all(server)
    .await
    .map_err(err("failed to read the server's scripts"))?;
    for row in scripts {
        let read = err("failed to read a script");
        let id: Uuid = row.try_get("id").map_err(&read)?;
        let settings: String = row.try_get("settings").map_err(&read)?;
        let settings: Settings = serde_json::from_str(&settings)
            .map_err(|error| ImportError(format!("script {id}'s settings: {error}")))?;
        let icon_id: Option<Uuid> = row.try_get("icon_id").map_err(&read)?;
        let version: i64 = row.try_get("version").map_err(&read)?;
        let imported = services
            .scripts
            .import(ImportScript {
                script_id: id,
                version: u64::try_from(version).unwrap_or(0),
                approved: row.try_get("is_public").map_err(&read)?,
                content: ScriptContent {
                    name: row.try_get("name").map_err(&read)?,
                    description: row.try_get("description").map_err(&read)?,
                    short_description: row.try_get("short_description").map_err(&read)?,
                    script_type: row.try_get("type").map_err(&read)?,
                    source: row.try_get("script").map_err(&read)?,
                    allowed_domains: settings.allowed_domains,
                    parameters: match settings.parameters {
                        Parameters::Keyed(parameters) => parameters,
                        Parameters::Legacy(_) => BTreeMap::new(),
                    },
                    uses_browser: row.try_get("uses_browser").map_err(&read)?,
                    icon_id: icon_id.and_then(|id| icon_ids.get(&id).copied()),
                },
                owner_id: owner.id,
                last_updated: from_unix_secs(row.try_get("last_updated").map_err(&read)?),
            })
            .await
            .map_err(|error| ImportError(format!("script {id}: {error}")))?;
        if imported {
            report.scripts_imported += 1;
        } else {
            report.scripts_skipped += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::icons::fake_png;
    use crate::tools::postgres::TestDatabase;

    /// A database holding fyde-server's `scripts` and `icons` tables, as
    /// its migrations leave them, in place of the store's own.
    async fn server_database() -> TestDatabase {
        let db = TestDatabase::create().await.unwrap();
        sqlx::raw_sql(
            "DROP TABLE api_tokens, script_versions, scripts, icons, sessions, users;
             CREATE TABLE icons (id UUID PRIMARY KEY, content BYTEA NOT NULL, \
               checksum TEXT NOT NULL UNIQUE, created_at BIGINT NOT NULL);
             CREATE TABLE scripts (id UUID PRIMARY KEY, user_id UUID NOT NULL, \
               name TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', \
               is_public BOOLEAN NOT NULL DEFAULT FALSE, version BIGINT NOT NULL, \
               script TEXT NOT NULL, settings TEXT NOT NULL DEFAULT '{\"parameters\":[]}', \
               checksum TEXT NOT NULL DEFAULT '', last_updated BIGINT NOT NULL, \
               short_description TEXT NOT NULL DEFAULT '', type TEXT NOT NULL DEFAULT 'parser', \
               icon_id UUID NULL REFERENCES icons (id), \
               uses_browser BOOLEAN NOT NULL DEFAULT FALSE);",
        )
        .execute(db.pool())
        .await
        .unwrap();
        db
    }

    #[tokio::test]
    async fn copies_scripts_and_icons_keeping_ids_and_versions() {
        // The store and the "server" are separate databases.
        let store = TestDatabase::create().await.unwrap();
        let services = crate::services(store.pool().clone()).unwrap();
        let admin = services
            .users
            .register(crate::domains::users::Register {
                username: "alice".to_string(),
                password: "a long password".to_string(),
            })
            .await
            .unwrap();
        let server = server_database().await;
        let icon_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO icons (id, content, checksum, created_at) VALUES ($1, $2, 'x', 1)",
        )
        .bind(icon_id)
        .bind(fake_png(b"logo"))
        .execute(server.pool())
        .await
        .unwrap();
        let public = Uuid::now_v7();
        let private = Uuid::now_v7();
        for (id, is_public, settings) in [
            (
                public,
                true,
                r#"{"parameters":{"username":{"label":"Login","placeholder":"","parameter_type":"string","required":true,"secret":false}},"allowed_domains":["alan.com"]}"#,
            ),
            (private, false, r#"{"parameters":[]}"#),
        ] {
            sqlx::query(
                "INSERT INTO scripts (id, user_id, name, description, short_description, \
                 is_public, icon_id, version, script, settings, checksum, last_updated, type, \
                 uses_browser) VALUES ($1, $2, 'Alan', 'd', 's', $3, $4, 12, 'return 1', $5, '', \
                 1700000000, 'scraper', true)",
            )
            .bind(id)
            .bind(Uuid::now_v7())
            .bind(is_public)
            .bind(icon_id)
            .bind(settings)
            .execute(server.pool())
            .await
            .unwrap();
        }

        let report = run(&services, server.pool(), "alice").await.unwrap();

        assert_eq!(
            report,
            Report {
                icons: 1,
                scripts_imported: 2,
                scripts_skipped: 0
            }
        );
        let live = services.scripts.fetch_live(public).await.unwrap().unwrap();
        assert_eq!(live.version, 12);
        assert_eq!(live.content.icon_id, Some(icon_id));
        assert_eq!(live.content.allowed_domains, vec!["alan.com"]);
        assert!(live.content.parameters["username"].required);
        assert_eq!(live.last_updated, from_unix_secs(1_700_000_000));
        assert_eq!(services.scripts.fetch_live(private).await.unwrap(), None);
        let pending = services.scripts.list_pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].script_id, pending[0].version), (private, 12));
        let owned = services.scripts.list_owned(admin.id).await.unwrap();
        assert_eq!(owned.len(), 2);

        let again = run(&services, server.pool(), "alice").await.unwrap();
        assert_eq!(
            again,
            Report {
                icons: 1,
                scripts_imported: 0,
                scripts_skipped: 2
            }
        );
    }

    #[tokio::test]
    async fn needs_an_admin_to_own_the_scripts() {
        let store = TestDatabase::create().await.unwrap();
        let services = crate::services(store.pool().clone()).unwrap();
        for username in ["alice", "bob"] {
            services
                .users
                .register(crate::domains::users::Register {
                    username: username.to_string(),
                    password: "a long password".to_string(),
                })
                .await
                .unwrap();
        }
        let server = server_database().await;

        assert!(run(&services, server.pool(), "bob").await.is_err());
        assert!(run(&services, server.pool(), "nobody").await.is_err());
    }
}
