use std::time::SystemTime;

use async_trait::async_trait;
#[cfg(test)]
use mockall::automock;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use super::{
    LiveScript, PendingVersion, Result, Review, ReviewStatus, Script, ScriptContent, ScriptVersion,
    ScriptsError, VersionSummary,
};
use crate::tools::time::{from_unix_secs, to_unix_secs};
use crate::tools::transactor::{self, Connection};

/// A script with its latest version and its latest approved one, as
/// [`ScriptsStorage::list`] reads them.
pub type Listing = (Script, VersionSummary, Option<VersionSummary>);

/// Persistence for scripts and their versions, no business logic (version
/// numbering, review rules, permissions) involved.
#[cfg_attr(test, automock)]
#[async_trait]
pub trait ScriptsStorage: Send + Sync {
    async fn insert_script(&self, id: Uuid, owner_id: Uuid, created_at: SystemTime) -> Result<()>;

    async fn insert_version(&self, version: &ScriptVersion) -> Result<()>;

    async fn fetch_script(&self, id: Uuid) -> Result<Option<Script>>;

    /// Every script owned by `owner_id` (every script if `None`), or only
    /// `script_id` if set, ordered by the name it's shown under.
    async fn list(&self, owner_id: Option<Uuid>, script_id: Option<Uuid>) -> Result<Vec<Listing>>;

    /// Every version of `script_id`, newest first.
    async fn list_versions(&self, script_id: Uuid) -> Result<Vec<VersionSummary>>;

    async fn fetch_version(&self, script_id: Uuid, version: u64) -> Result<Option<ScriptVersion>>;

    async fn fetch_latest_version(&self, script_id: Uuid) -> Result<Option<ScriptVersion>>;

    /// The oldest script `owner_id` owns whose latest version is named
    /// `name`, if any.
    async fn find_owned_by_name(&self, owner_id: Uuid, name: &str) -> Result<Option<Uuid>>;

    /// Marks every pending version of `script_id` superseded, returning how
    /// many there were.
    async fn supersede_pending(&self, script_id: Uuid) -> Result<u64>;

    /// Records `review` on `script_id`'s `version`, returning whether it
    /// exists.
    async fn set_review(&self, script_id: Uuid, version: u64, review: &Review) -> Result<bool>;

    /// Every pending version, oldest upload first.
    async fn list_pending(&self) -> Result<Vec<PendingVersion>>;

    /// Deletes `script_id` and all its versions, returning whether it
    /// existed.
    async fn delete(&self, script_id: Uuid) -> Result<bool>;

    /// Gives every script of `from` to `to`, returning how many there were.
    async fn transfer_ownership(&self, from: Uuid, to: Uuid) -> Result<u64>;

    /// The latest approved version of every script that has one, most
    /// recently approved first, their sources left empty.
    async fn list_live(&self) -> Result<Vec<LiveScript>>;

    /// The latest approved version of `script_id`, if any.
    async fn fetch_live(&self, script_id: Uuid) -> Result<Option<ScriptVersion>>;
}

pub struct PostgresScriptsStorage {
    pool: PgPool,
}

impl PostgresScriptsStorage {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The connection every query here runs on: the caller's transaction if
    /// there is one (see [`transactor::acquire`]).
    async fn connection(&self) -> Result<Connection> {
        transactor::acquire(&self.pool).await.map_err(|err| {
            ScriptsError::Storage(format!("failed to acquire a database connection: {err}"))
        })
    }
}

fn storage(context: &'static str) -> impl Fn(sqlx::Error) -> ScriptsError {
    move |err| ScriptsError::Storage(format!("{context}: {err}"))
}

fn json_err(err: serde_json::Error) -> ScriptsError {
    ScriptsError::Storage(format!("failed to encode or decode JSON: {err}"))
}

fn version_number(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn status(value: &str) -> Result<ReviewStatus> {
    ReviewStatus::parse(value)
        .ok_or_else(|| ScriptsError::Storage(format!("unknown review status {value:?}")))
}

fn row_to_script(row: &PgRow) -> Result<Script> {
    let get = storage("failed to read a script");
    Ok(Script {
        id: row.try_get("id").map_err(&get)?,
        owner_id: row.try_get("owner_id").map_err(&get)?,
        owner_username: row.try_get("owner_username").map_err(&get)?,
        created_at: from_unix_secs(row.try_get("created_at").map_err(&get)?),
    })
}

/// Reads a [`VersionSummary`] from the columns named `<prefix>version`,
/// `<prefix>name`, ...; `None` if `<prefix>version` is NULL (no such
/// version, through a `LEFT JOIN`).
fn row_to_summary(row: &PgRow, prefix: &str) -> Result<Option<VersionSummary>> {
    let get = storage("failed to read a script version");
    let column = |name: &str| format!("{prefix}{name}");
    let Some(version) = row
        .try_get::<Option<i64>, _>(column("version").as_str())
        .map_err(&get)?
    else {
        return Ok(None);
    };
    let reviewed_at: Option<i64> = row.try_get(column("reviewed_at").as_str()).map_err(&get)?;
    Ok(Some(VersionSummary {
        version: version_number(version),
        name: row.try_get(column("name").as_str()).map_err(&get)?,
        short_description: row
            .try_get(column("short_description").as_str())
            .map_err(&get)?,
        script_type: row.try_get(column("type").as_str()).map_err(&get)?,
        icon_id: row.try_get(column("icon_id").as_str()).map_err(&get)?,
        uploaded_at: from_unix_secs(row.try_get(column("uploaded_at").as_str()).map_err(&get)?),
        status: status(row.try_get(column("status").as_str()).map_err(&get)?)?,
        note: row.try_get(column("review_note").as_str()).map_err(&get)?,
        reviewed_at: reviewed_at.map(from_unix_secs),
    }))
}

/// The columns [`row_to_version`] reads, but `source`, read as an empty
/// string.
const VERSION_COLUMNS_BUT_SOURCE: &str = "script_id, version, name, description, \
    short_description, type, '' AS source, allowed_domains, parameters, uses_browser, icon_id, \
    uploaded_by, uploaded_at, status, review_note, reviewed_by, reviewed_at";

fn row_to_version(row: &PgRow) -> Result<ScriptVersion> {
    let get = storage("failed to read a script version");
    let allowed_domains: String = row.try_get("allowed_domains").map_err(&get)?;
    let parameters: String = row.try_get("parameters").map_err(&get)?;
    let reviewed_at: Option<i64> = row.try_get("reviewed_at").map_err(&get)?;
    Ok(ScriptVersion {
        script_id: row.try_get("script_id").map_err(&get)?,
        version: version_number(row.try_get("version").map_err(&get)?),
        content: ScriptContent {
            name: row.try_get("name").map_err(&get)?,
            description: row.try_get("description").map_err(&get)?,
            short_description: row.try_get("short_description").map_err(&get)?,
            script_type: row.try_get("type").map_err(&get)?,
            source: row.try_get("source").map_err(&get)?,
            allowed_domains: serde_json::from_str(&allowed_domains).map_err(json_err)?,
            parameters: serde_json::from_str(&parameters).map_err(json_err)?,
            uses_browser: row.try_get("uses_browser").map_err(&get)?,
            icon_id: row.try_get("icon_id").map_err(&get)?,
        },
        uploaded_by: row.try_get("uploaded_by").map_err(&get)?,
        uploaded_at: from_unix_secs(row.try_get("uploaded_at").map_err(&get)?),
        review: Review {
            status: status(row.try_get("status").map_err(&get)?)?,
            note: row.try_get("review_note").map_err(&get)?,
            reviewed_by: row.try_get("reviewed_by").map_err(&get)?,
            reviewed_at: reviewed_at.map(from_unix_secs),
        },
    })
}

/// `version` as what fyde is served: approved, so `reviewed_at` is set.
pub fn live(version: ScriptVersion) -> LiveScript {
    LiveScript {
        script_id: version.script_id,
        version: version.version,
        last_updated: version.review.reviewed_at.unwrap_or(version.uploaded_at),
        content: version.content,
    }
}

#[async_trait]
impl ScriptsStorage for PostgresScriptsStorage {
    async fn insert_script(&self, id: Uuid, owner_id: Uuid, created_at: SystemTime) -> Result<()> {
        let mut conn = self.connection().await?;
        sqlx::query("INSERT INTO scripts (id, owner_id, created_at) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(owner_id)
            .bind(to_unix_secs(created_at))
            .execute(&mut *conn)
            .await
            .map_err(storage("failed to insert a script"))?;
        Ok(())
    }

    async fn insert_version(&self, version: &ScriptVersion) -> Result<()> {
        let mut conn = self.connection().await?;
        let content = &version.content;
        sqlx::query(
            "INSERT INTO script_versions (script_id, version, name, description, \
             short_description, type, source, allowed_domains, parameters, uses_browser, \
             icon_id, uploaded_by, uploaded_at, status, review_note, reviewed_by, reviewed_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
        )
        .bind(version.script_id)
        .bind(i64::try_from(version.version).unwrap_or(i64::MAX))
        .bind(&content.name)
        .bind(&content.description)
        .bind(&content.short_description)
        .bind(&content.script_type)
        .bind(&content.source)
        .bind(serde_json::to_string(&content.allowed_domains).map_err(json_err)?)
        .bind(serde_json::to_string(&content.parameters).map_err(json_err)?)
        .bind(content.uses_browser)
        .bind(content.icon_id)
        .bind(version.uploaded_by)
        .bind(to_unix_secs(version.uploaded_at))
        .bind(version.review.status.as_str())
        .bind(&version.review.note)
        .bind(version.review.reviewed_by)
        .bind(version.review.reviewed_at.map(to_unix_secs))
        .execute(&mut *conn)
        .await
        .map_err(storage("failed to insert a script version"))?;
        Ok(())
    }

    async fn fetch_script(&self, id: Uuid) -> Result<Option<Script>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT s.id, s.owner_id, u.username AS owner_username, s.created_at \
             FROM scripts s JOIN users u ON u.id = s.owner_id WHERE s.id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(storage("failed to fetch a script"))?;
        row.as_ref().map(row_to_script).transpose()
    }

    async fn list(&self, owner_id: Option<Uuid>, script_id: Option<Uuid>) -> Result<Vec<Listing>> {
        let mut conn = self.connection().await?;
        let rows = sqlx::query(
            "SELECT s.id, s.owner_id, u.username AS owner_username, s.created_at, \
               l.version AS l_version, l.name AS l_name, \
               l.short_description AS l_short_description, l.type AS l_type, \
               l.icon_id AS l_icon_id, l.uploaded_at AS l_uploaded_at, l.status AS l_status, \
               l.review_note AS l_review_note, l.reviewed_at AS l_reviewed_at, \
               a.version AS a_version, a.name AS a_name, \
               a.short_description AS a_short_description, a.type AS a_type, \
               a.icon_id AS a_icon_id, a.uploaded_at AS a_uploaded_at, a.status AS a_status, \
               a.review_note AS a_review_note, a.reviewed_at AS a_reviewed_at \
             FROM scripts s \
             JOIN users u ON u.id = s.owner_id \
             JOIN LATERAL ( \
               SELECT * FROM script_versions v WHERE v.script_id = s.id \
               ORDER BY v.version DESC LIMIT 1 \
             ) l ON TRUE \
             LEFT JOIN LATERAL ( \
               SELECT * FROM script_versions v WHERE v.script_id = s.id AND v.status = 'approved' \
               ORDER BY v.version DESC LIMIT 1 \
             ) a ON TRUE \
             WHERE ($1::UUID IS NULL OR s.owner_id = $1) AND ($2::UUID IS NULL OR s.id = $2) \
             ORDER BY lower(COALESCE(a.name, l.name)), s.id",
        )
        .bind(owner_id)
        .bind(script_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(storage("failed to list scripts"))?;
        rows.iter()
            .map(|row| {
                let latest = row_to_summary(row, "l_")?.ok_or_else(|| {
                    ScriptsError::Storage("a listed script has no version".to_string())
                })?;
                Ok((row_to_script(row)?, latest, row_to_summary(row, "a_")?))
            })
            .collect()
    }

    async fn list_versions(&self, script_id: Uuid) -> Result<Vec<VersionSummary>> {
        let mut conn = self.connection().await?;
        let rows = sqlx::query(
            "SELECT version, name, short_description, type, icon_id, uploaded_at, status, \
             review_note, reviewed_at FROM script_versions WHERE script_id = $1 \
             ORDER BY version DESC",
        )
        .bind(script_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(storage("failed to list script versions"))?;
        rows.iter()
            .filter_map(|row| row_to_summary(row, "").transpose())
            .collect()
    }

    async fn fetch_version(&self, script_id: Uuid, version: u64) -> Result<Option<ScriptVersion>> {
        let mut conn = self.connection().await?;
        let row =
            sqlx::query("SELECT * FROM script_versions WHERE script_id = $1 AND version = $2")
                .bind(script_id)
                .bind(i64::try_from(version).unwrap_or(i64::MAX))
                .fetch_optional(&mut *conn)
                .await
                .map_err(storage("failed to fetch a script version"))?;
        row.as_ref().map(row_to_version).transpose()
    }

    async fn find_owned_by_name(&self, owner_id: Uuid, name: &str) -> Result<Option<Uuid>> {
        let mut conn = self.connection().await?;
        sqlx::query_scalar(
            "SELECT s.id FROM scripts s \
             JOIN LATERAL ( \
               SELECT name FROM script_versions v WHERE v.script_id = s.id \
               ORDER BY v.version DESC LIMIT 1 \
             ) l ON TRUE \
             WHERE s.owner_id = $1 AND l.name = $2 \
             ORDER BY s.created_at, s.id LIMIT 1",
        )
        .bind(owner_id)
        .bind(name)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| ScriptsError::Storage(format!("failed to find a script by name: {err}")))
    }

    async fn fetch_latest_version(&self, script_id: Uuid) -> Result<Option<ScriptVersion>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT * FROM script_versions WHERE script_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(script_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(storage("failed to fetch a script's latest version"))?;
        row.as_ref().map(row_to_version).transpose()
    }

    async fn supersede_pending(&self, script_id: Uuid) -> Result<u64> {
        let mut conn = self.connection().await?;
        let result = sqlx::query(
            "UPDATE script_versions SET status = 'superseded' \
             WHERE script_id = $1 AND status = 'pending'",
        )
        .bind(script_id)
        .execute(&mut *conn)
        .await
        .map_err(storage("failed to supersede pending versions"))?;
        Ok(result.rows_affected())
    }

    async fn set_review(&self, script_id: Uuid, version: u64, review: &Review) -> Result<bool> {
        let mut conn = self.connection().await?;
        let result = sqlx::query(
            "UPDATE script_versions SET status = $3, review_note = $4, reviewed_by = $5, \
             reviewed_at = $6 WHERE script_id = $1 AND version = $2",
        )
        .bind(script_id)
        .bind(i64::try_from(version).unwrap_or(i64::MAX))
        .bind(review.status.as_str())
        .bind(&review.note)
        .bind(review.reviewed_by)
        .bind(review.reviewed_at.map(to_unix_secs))
        .execute(&mut *conn)
        .await
        .map_err(storage("failed to record a review"))?;
        Ok(result.rows_affected() > 0)
    }

    async fn list_pending(&self) -> Result<Vec<PendingVersion>> {
        let mut conn = self.connection().await?;
        let rows = sqlx::query(
            "SELECT v.script_id, v.version, v.name, v.uploaded_at, u.username AS owner_username, \
               EXISTS (SELECT 1 FROM script_versions a WHERE a.script_id = v.script_id \
                       AND a.status = 'approved') AS is_update \
             FROM script_versions v \
             JOIN scripts s ON s.id = v.script_id \
             JOIN users u ON u.id = s.owner_id \
             WHERE v.status = 'pending' \
             ORDER BY v.uploaded_at, v.script_id",
        )
        .fetch_all(&mut *conn)
        .await
        .map_err(storage("failed to list pending versions"))?;
        rows.iter()
            .map(|row| {
                let get = storage("failed to read a pending version");
                Ok(PendingVersion {
                    script_id: row.try_get("script_id").map_err(&get)?,
                    version: version_number(row.try_get("version").map_err(&get)?),
                    name: row.try_get("name").map_err(&get)?,
                    owner_username: row.try_get("owner_username").map_err(&get)?,
                    uploaded_at: from_unix_secs(row.try_get("uploaded_at").map_err(&get)?),
                    is_update: row.try_get("is_update").map_err(&get)?,
                })
            })
            .collect()
    }

    async fn delete(&self, script_id: Uuid) -> Result<bool> {
        let mut conn = self.connection().await?;
        sqlx::query("DELETE FROM script_versions WHERE script_id = $1")
            .bind(script_id)
            .execute(&mut *conn)
            .await
            .map_err(storage("failed to delete a script's versions"))?;
        let result = sqlx::query("DELETE FROM scripts WHERE id = $1")
            .bind(script_id)
            .execute(&mut *conn)
            .await
            .map_err(storage("failed to delete a script"))?;
        Ok(result.rows_affected() > 0)
    }

    async fn list_live(&self) -> Result<Vec<LiveScript>> {
        let mut conn = self.connection().await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT * FROM ( \
               SELECT DISTINCT ON (script_id) {VERSION_COLUMNS_BUT_SOURCE} FROM script_versions \
               WHERE status = 'approved' ORDER BY script_id, version DESC \
             ) live ORDER BY COALESCE(reviewed_at, uploaded_at) DESC, script_id"
        )))
        .fetch_all(&mut *conn)
        .await
        .map_err(storage("failed to list live scripts"))?;
        rows.iter()
            .map(|row| row_to_version(row).map(live))
            .collect()
    }

    async fn fetch_live(&self, script_id: Uuid) -> Result<Option<ScriptVersion>> {
        let mut conn = self.connection().await?;
        let row = sqlx::query(
            "SELECT * FROM script_versions WHERE script_id = $1 AND status = 'approved' \
             ORDER BY version DESC LIMIT 1",
        )
        .bind(script_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(storage("failed to fetch a live script"))?;
        row.as_ref().map(row_to_version).transpose()
    }

    async fn transfer_ownership(&self, from: Uuid, to: Uuid) -> Result<u64> {
        let mut conn = self.connection().await?;
        let result = sqlx::query("UPDATE scripts SET owner_id = $2 WHERE owner_id = $1")
            .bind(from)
            .bind(to)
            .execute(&mut *conn)
            .await
            .map_err(storage("failed to transfer scripts"))?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::scripts::{FakeContent, FakeScriptVersion};
    use crate::domains::users::{FakeUser, PostgresUsersStorage, UsersStorage};
    use crate::testing::time;
    use crate::tools::postgres::TestDatabase;

    struct Setup {
        _db: TestDatabase,
        storage: PostgresScriptsStorage,
        owner: crate::domains::users::User,
    }

    async fn setup() -> Setup {
        let db = TestDatabase::create().await.unwrap();
        let owner = FakeUser::new().build();
        PostgresUsersStorage::new(db.pool().clone())
            .insert(&owner, "hash")
            .await
            .unwrap();
        Setup {
            storage: PostgresScriptsStorage::new(db.pool().clone()),
            _db: db,
            owner,
        }
    }

    fn approved(at: u64) -> Review {
        Review {
            status: ReviewStatus::Approved,
            note: "ok".to_string(),
            reviewed_by: None,
            reviewed_at: Some(time(at)),
        }
    }

    impl Setup {
        async fn script(&self, versions: Vec<ScriptVersion>) -> Uuid {
            let id = versions[0].script_id;
            self.storage
                .insert_script(id, self.owner.id, time(1_000))
                .await
                .unwrap();
            for version in versions {
                self.storage.insert_version(&version).await.unwrap();
            }
            id
        }
    }

    #[tokio::test]
    async fn round_trips_a_version() {
        let setup = setup().await;
        let id = Uuid::now_v7();
        let version = FakeScriptVersion::new(id)
            .with_uploaded_by(setup.owner.id)
            .build();
        setup.script(vec![version.clone()]).await;

        assert_eq!(
            setup.storage.fetch_version(id, 1).await.unwrap(),
            Some(version.clone())
        );
        assert_eq!(
            setup.storage.fetch_latest_version(id).await.unwrap(),
            Some(version)
        );
        assert_eq!(setup.storage.fetch_version(id, 2).await.unwrap(), None);
        let script = setup.storage.fetch_script(id).await.unwrap().unwrap();
        assert_eq!(script.owner_username, setup.owner.username);
    }

    #[tokio::test]
    async fn finds_an_owned_script_by_its_latest_name() {
        let setup = setup().await;
        let renamed = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(renamed)
                    .with_content(FakeContent::new().with_name("Ameli").build())
                    .build(),
                FakeScriptVersion::new(renamed)
                    .with_version(2)
                    .with_content(FakeContent::new().with_name("Ameli old").build())
                    .build(),
            ])
            .await;
        let ameli = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(ameli)
                    .with_content(FakeContent::new().with_name("Ameli").build())
                    .build(),
            ])
            .await;

        let found = setup
            .storage
            .find_owned_by_name(setup.owner.id, "Ameli")
            .await
            .unwrap();
        let someone_elses = setup
            .storage
            .find_owned_by_name(Uuid::now_v7(), "Ameli")
            .await
            .unwrap();

        assert_eq!(found, Some(ameli));
        assert_eq!(someone_elses, None);
    }

    #[tokio::test]
    async fn lists_the_latest_and_the_live_version_of_each_script_by_name() {
        let setup = setup().await;
        let zed = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(zed)
                    .with_content(FakeContent::new().with_name("Zed").build())
                    .with_review(approved(2_000))
                    .build(),
                FakeScriptVersion::new(zed)
                    .with_version(2)
                    .with_content(FakeContent::new().with_name("Zed 2").build())
                    .build(),
            ])
            .await;
        let alpha = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(alpha)
                    .with_content(FakeContent::new().with_name("alpha").build())
                    .build(),
            ])
            .await;

        let listed = setup.storage.list(None, None).await.unwrap();

        let shown: Vec<_> = listed
            .iter()
            .map(|(script, latest, live)| {
                (
                    script.id,
                    latest.version,
                    live.as_ref().map(|live| live.version),
                )
            })
            .collect();
        assert_eq!(shown, vec![(alpha, 1, None), (zed, 2, Some(1))]);
        assert_eq!(setup.storage.list(None, Some(zed)).await.unwrap().len(), 1);
        assert_eq!(
            setup
                .storage
                .list(Some(Uuid::now_v7()), None)
                .await
                .unwrap()
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn supersedes_reviews_and_lists_pending_versions() {
        let setup = setup().await;
        let id = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(id)
                    .with_review(approved(1_500))
                    .build(),
                FakeScriptVersion::new(id)
                    .with_version(2)
                    .with_uploaded_at(time(2_000))
                    .build(),
            ])
            .await;

        let pending = setup.storage.list_pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].version, pending[0].is_update), (2, true));

        assert_eq!(setup.storage.supersede_pending(id).await.unwrap(), 1);
        assert!(setup.storage.list_pending().await.unwrap().is_empty());

        assert!(
            setup
                .storage
                .set_review(id, 2, &approved(3_000))
                .await
                .unwrap()
        );
        assert!(
            !setup
                .storage
                .set_review(id, 9, &approved(3_000))
                .await
                .unwrap()
        );
        let versions = setup.storage.list_versions(id).await.unwrap();
        assert_eq!(
            versions
                .iter()
                .map(|v| (v.version, v.status))
                .collect::<Vec<_>>(),
            vec![(2, ReviewStatus::Approved), (1, ReviewStatus::Approved)]
        );
    }

    #[tokio::test]
    async fn lists_and_fetches_the_live_version_of_each_script() {
        let setup = setup().await;
        let older = setup
            .script(vec![
                FakeScriptVersion::new(Uuid::now_v7())
                    .with_review(approved(1_000))
                    .build(),
            ])
            .await;
        let newer = Uuid::now_v7();
        setup
            .script(vec![
                FakeScriptVersion::new(newer)
                    .with_review(approved(2_000))
                    .build(),
                FakeScriptVersion::new(newer)
                    .with_version(2)
                    .with_review(approved(3_000))
                    .build(),
                FakeScriptVersion::new(newer).with_version(3).build(),
            ])
            .await;
        let never = setup
            .script(vec![FakeScriptVersion::new(Uuid::now_v7()).build()])
            .await;

        let listed = setup.storage.list_live().await.unwrap();

        assert_eq!(
            listed
                .iter()
                .map(|live| (live.script_id, live.version, live.last_updated))
                .collect::<Vec<_>>(),
            vec![(newer, 2, time(3_000)), (older, 1, time(1_000))]
        );
        assert!(listed.iter().all(|live| live.content.source.is_empty()));
        let fetched = setup.storage.fetch_live(newer).await.unwrap().unwrap();
        assert_eq!(fetched.version, 2);
        assert!(!fetched.content.source.is_empty());
        assert_eq!(setup.storage.fetch_live(never).await.unwrap(), None);
    }

    #[tokio::test]
    async fn deletes_a_script_with_its_versions() {
        let setup = setup().await;
        let id = setup
            .script(vec![FakeScriptVersion::new(Uuid::now_v7()).build()])
            .await;

        assert!(setup.storage.delete(id).await.unwrap());
        assert!(!setup.storage.delete(id).await.unwrap());
        assert_eq!(setup.storage.fetch_version(id, 1).await.unwrap(), None);
    }

    #[tokio::test]
    async fn transfers_ownership() {
        let setup = setup().await;
        let id = setup
            .script(vec![FakeScriptVersion::new(Uuid::now_v7()).build()])
            .await;
        let heir = FakeUser::new().build();
        PostgresUsersStorage::new(setup._db.pool().clone())
            .insert(&heir, "hash")
            .await
            .unwrap();

        assert_eq!(
            setup
                .storage
                .transfer_ownership(setup.owner.id, heir.id)
                .await
                .unwrap(),
            1
        );
        let script = setup.storage.fetch_script(id).await.unwrap().unwrap();
        assert_eq!(script.owner_id, heir.id);
    }
}
