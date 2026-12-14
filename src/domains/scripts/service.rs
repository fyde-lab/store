use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;
use validator::Validate;

use super::storage_postgres::{Listing, ScriptsStorage};
use super::{
    Actor, Decision, DeleteScript, ImportScript, ListingStatus, LiveScript, PendingVersion,
    Publish, Published, Result, Review, ReviewStatus, ReviewVersion, Script, ScriptDetails,
    ScriptSummary, ScriptVersion, ScriptsError, ScriptsService, Upload, UploadVersion,
    VersionDetails,
};
use crate::domains::icons::IconsService;
use crate::tools::clock::ClockProvider;
use crate::tools::transactor::Transactor;
use crate::tools::uuid::UuidProvider;
use crate::tools::validation;

pub struct DefaultScriptsService {
    storage: Arc<dyn ScriptsStorage>,
    icons: Arc<dyn IconsService>,
    transactor: Arc<dyn Transactor>,
    uuids: Arc<dyn UuidProvider>,
    clock: Arc<dyn ClockProvider>,
}

impl DefaultScriptsService {
    pub fn new(
        storage: Arc<dyn ScriptsStorage>,
        icons: Arc<dyn IconsService>,
        transactor: Arc<dyn Transactor>,
        uuids: Arc<dyn UuidProvider>,
        clock: Arc<dyn ClockProvider>,
    ) -> Self {
        Self {
            storage,
            icons,
            transactor,
            uuids,
            clock,
        }
    }

    async fn icon_id(&self, icon: Option<Vec<u8>>) -> Result<Option<Uuid>> {
        match icon {
            Some(content) => Ok(Some(self.icons.create(content).await?)),
            None => Ok(None),
        }
    }
}

fn validate(input: &impl Validate) -> Result<()> {
    input
        .validate()
        .map_err(|errors| ScriptsError::InvalidInput(validation::describe(&errors)))
}

fn may_manage(actor: &Actor, script: &Script) -> bool {
    actor.is_admin || actor.id == script.owner_id
}

/// Where a script stands, from its latest and its live version.
fn listing_status(
    latest: &super::VersionSummary,
    live: Option<&super::VersionSummary>,
) -> ListingStatus {
    match (live, latest.status) {
        (Some(live), ReviewStatus::Pending) if live.version < latest.version => {
            ListingStatus::UpdatePending
        }
        (Some(_), _) => ListingStatus::Approved,
        (None, ReviewStatus::Pending) => ListingStatus::Pending,
        (None, _) => ListingStatus::Rejected,
    }
}

fn summary((script, latest, live): Listing) -> ScriptSummary {
    let status = listing_status(&latest, live.as_ref());
    ScriptSummary {
        script,
        latest,
        live,
        status,
    }
}

#[async_trait]
impl ScriptsService for DefaultScriptsService {
    async fn upload(&self, input: Upload) -> Result<Uuid> {
        validate(&input)?;
        let Upload {
            actor,
            mut content,
            icon,
        } = input;
        let id = self.uuids.generate();
        let now = self.clock.now();
        self.transactor
            .transaction(async {
                content.icon_id = self.icon_id(icon).await?;
                self.storage.insert_script(id, actor.id, now).await?;
                self.storage
                    .insert_version(&ScriptVersion {
                        script_id: id,
                        version: 1,
                        content,
                        uploaded_by: Some(actor.id),
                        uploaded_at: now,
                        review: Review::pending(),
                    })
                    .await?;
                Ok(id)
            })
            .await
    }

    async fn upload_version(&self, input: UploadVersion) -> Result<u64> {
        validate(&input)?;
        let UploadVersion {
            actor,
            script_id,
            mut content,
            icon,
        } = input;
        let now = self.clock.now();
        self.transactor
            .transaction(async {
                let script = self
                    .storage
                    .fetch_script(script_id)
                    .await?
                    .ok_or(ScriptsError::NotFound)?;
                if !may_manage(&actor, &script) {
                    return Err(ScriptsError::NotAllowed(
                        "only its owner or an admin can update a script".to_string(),
                    ));
                }
                let latest = self
                    .storage
                    .fetch_latest_version(script_id)
                    .await?
                    .ok_or_else(|| {
                        ScriptsError::Storage(format!("script {script_id} has no version"))
                    })?;
                content.icon_id = match self.icon_id(icon).await? {
                    Some(id) => Some(id),
                    None => latest.content.icon_id,
                };
                self.storage.supersede_pending(script_id).await?;
                let version = latest.version + 1;
                self.storage
                    .insert_version(&ScriptVersion {
                        script_id,
                        version,
                        content,
                        uploaded_by: Some(actor.id),
                        uploaded_at: now,
                        review: Review::pending(),
                    })
                    .await?;
                Ok(version)
            })
            .await
    }

    async fn publish(&self, input: Publish) -> Result<Published> {
        validate(&input)?;
        let Publish {
            actor,
            mut content,
            icon,
        } = input;
        let now = self.clock.now();
        self.transactor
            .transaction(async {
                let icon_id = self.icon_id(icon).await?;
                let existing = self
                    .storage
                    .find_owned_by_name(actor.id, &content.name)
                    .await?;
                let Some(script_id) = existing else {
                    let script_id = self.uuids.generate();
                    content.icon_id = icon_id;
                    self.storage.insert_script(script_id, actor.id, now).await?;
                    self.storage
                        .insert_version(&ScriptVersion {
                            script_id,
                            version: 1,
                            content,
                            uploaded_by: Some(actor.id),
                            uploaded_at: now,
                            review: Review::pending(),
                        })
                        .await?;
                    return Ok(Published {
                        script_id,
                        version: 1,
                        status: ReviewStatus::Pending,
                        changed: true,
                    });
                };

                let latest = self
                    .storage
                    .fetch_latest_version(script_id)
                    .await?
                    .ok_or_else(|| {
                        ScriptsError::Storage(format!("script {script_id} has no version"))
                    })?;
                content.icon_id = icon_id.or(latest.content.icon_id);
                if content == latest.content {
                    return Ok(Published {
                        script_id,
                        version: latest.version,
                        status: latest.review.status,
                        changed: false,
                    });
                }
                self.storage.supersede_pending(script_id).await?;
                let version = latest.version + 1;
                self.storage
                    .insert_version(&ScriptVersion {
                        script_id,
                        version,
                        content,
                        uploaded_by: Some(actor.id),
                        uploaded_at: now,
                        review: Review::pending(),
                    })
                    .await?;
                Ok(Published {
                    script_id,
                    version,
                    status: ReviewStatus::Pending,
                    changed: true,
                })
            })
            .await
    }

    async fn review(&self, input: ReviewVersion) -> Result<()> {
        if !input.actor.is_admin {
            return Err(ScriptsError::NotAllowed(
                "only admins review scripts".to_string(),
            ));
        }
        validate(&input)?;
        let note = input.note.trim().to_string();
        if input.decision == Decision::Reject && note.is_empty() {
            return Err(ScriptsError::InvalidInput(
                "note: tell the author why the script is rejected".to_string(),
            ));
        }
        let review = Review {
            status: match input.decision {
                Decision::Approve => ReviewStatus::Approved,
                Decision::Reject => ReviewStatus::Rejected,
            },
            note,
            reviewed_by: Some(input.actor.id),
            reviewed_at: Some(self.clock.now()),
        };
        self.transactor
            .transaction(async {
                let latest = self
                    .storage
                    .fetch_latest_version(input.script_id)
                    .await?
                    .ok_or(ScriptsError::NotFound)?;
                if latest.version != input.version || latest.review.status != ReviewStatus::Pending
                {
                    return Err(ScriptsError::NotAllowed(
                        "only the latest version can be reviewed, while it's pending".to_string(),
                    ));
                }
                self.storage
                    .set_review(input.script_id, input.version, &review)
                    .await?;
                Ok(())
            })
            .await
    }

    async fn delete(&self, input: DeleteScript) -> Result<()> {
        self.transactor
            .transaction(async {
                let script = self
                    .storage
                    .fetch_script(input.script_id)
                    .await?
                    .ok_or(ScriptsError::NotFound)?;
                if !may_manage(&input.actor, &script) {
                    return Err(ScriptsError::NotAllowed(
                        "only its owner or an admin can delete a script".to_string(),
                    ));
                }
                self.storage.delete(input.script_id).await?;
                Ok(())
            })
            .await
    }

    async fn list(&self) -> Result<Vec<ScriptSummary>> {
        Ok(self
            .storage
            .list(None, None)
            .await?
            .into_iter()
            .map(summary)
            .collect())
    }

    async fn list_owned(&self, owner_id: Uuid) -> Result<Vec<ScriptSummary>> {
        Ok(self
            .storage
            .list(Some(owner_id), None)
            .await?
            .into_iter()
            .map(summary)
            .collect())
    }

    async fn details(
        &self,
        viewer: Option<Actor>,
        script_id: Uuid,
    ) -> Result<Option<ScriptDetails>> {
        let Some(listing) = self.storage.list(None, Some(script_id)).await?.pop() else {
            return Ok(None);
        };
        let can_manage = viewer.is_some_and(|viewer| may_manage(&viewer, &listing.0));
        let mut versions = self.storage.list_versions(script_id).await?;
        if !can_manage {
            // Review notes are for the author.
            for version in &mut versions {
                version.note.clear();
            }
        }
        Ok(Some(ScriptDetails {
            summary: summary(listing),
            versions,
            can_manage,
        }))
    }

    async fn fetch_version(
        &self,
        viewer: Option<Actor>,
        script_id: Uuid,
        version: u64,
    ) -> Result<VersionDetails> {
        let found = self
            .storage
            .fetch_version(script_id, version)
            .await?
            .ok_or(ScriptsError::NotFound)?;
        let can_manage = match viewer {
            Some(viewer) => {
                let script = self
                    .storage
                    .fetch_script(script_id)
                    .await?
                    .ok_or(ScriptsError::NotFound)?;
                may_manage(&viewer, &script)
            }
            None => false,
        };
        if found.review.status != ReviewStatus::Approved && !can_manage {
            return Err(ScriptsError::NotFound);
        }
        let can_review = if viewer.is_some_and(|viewer| viewer.is_admin)
            && found.review.status == ReviewStatus::Pending
        {
            // Pending versions are always the latest (an upload supersedes
            // the previous pending one), but checked rather than assumed.
            self.storage
                .fetch_latest_version(script_id)
                .await?
                .is_some_and(|latest| latest.version == version)
        } else {
            false
        };
        let mut found = found;
        if !can_manage {
            found.review.note.clear();
        }
        Ok(VersionDetails {
            version: found,
            can_review,
        })
    }

    async fn list_pending(&self) -> Result<Vec<PendingVersion>> {
        self.storage.list_pending().await
    }

    async fn transfer_ownership(&self, from: Uuid, to: Uuid) -> Result<u64> {
        self.storage.transfer_ownership(from, to).await
    }

    async fn list_live(&self) -> Result<Vec<LiveScript>> {
        self.storage.list_live().await
    }

    async fn fetch_live(&self, script_id: Uuid) -> Result<Option<LiveScript>> {
        Ok(self
            .storage
            .fetch_live(script_id)
            .await?
            .map(super::storage_postgres::live))
    }

    async fn import(&self, input: ImportScript) -> Result<bool> {
        validate(&input)?;
        if input.version == 0 {
            return Err(ScriptsError::InvalidInput(
                "version: must be at least 1".to_string(),
            ));
        }
        let review = if input.approved {
            Review {
                status: ReviewStatus::Approved,
                note: "Imported from fyde-server.".to_string(),
                reviewed_by: Some(input.owner_id),
                reviewed_at: Some(input.last_updated),
            }
        } else {
            Review::pending()
        };
        self.transactor
            .transaction(async {
                if self.storage.fetch_script(input.script_id).await?.is_some() {
                    return Ok(false);
                }
                self.storage
                    .insert_script(input.script_id, input.owner_id, input.last_updated)
                    .await?;
                self.storage
                    .insert_version(&ScriptVersion {
                        script_id: input.script_id,
                        version: input.version,
                        content: input.content.clone(),
                        uploaded_by: Some(input.owner_id),
                        uploaded_at: input.last_updated,
                        review: review.clone(),
                    })
                    .await?;
                Ok(true)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use mockall::predicate::eq;

    use super::*;
    use crate::domains::icons::MockIconsService;
    use crate::domains::scripts::storage_postgres::MockScriptsStorage;
    use crate::domains::scripts::{FakeContent, FakeScript, FakeScriptVersion, VersionSummary};
    use crate::testing::time;
    use crate::tools::clock::MockClockProvider;
    use crate::tools::transactor::FakeTransactor;
    use crate::tools::uuid::MockUuidProvider;

    struct Mocks {
        storage: MockScriptsStorage,
        icons: MockIconsService,
        uuids: MockUuidProvider,
        clock: MockClockProvider,
    }

    impl Mocks {
        fn new() -> Self {
            let mut clock = MockClockProvider::new();
            clock.expect_now().return_const(time(5_000));
            Self {
                storage: MockScriptsStorage::new(),
                icons: MockIconsService::new(),
                uuids: MockUuidProvider::new(),
                clock,
            }
        }

        fn service(self, transactor: Arc<FakeTransactor>) -> DefaultScriptsService {
            DefaultScriptsService::new(
                Arc::new(self.storage),
                Arc::new(self.icons),
                transactor,
                Arc::new(self.uuids),
                Arc::new(self.clock),
            )
        }

        fn with_script(&mut self, script: &Script) {
            let returned = script.clone();
            self.storage
                .expect_fetch_script()
                .with(eq(script.id))
                .returning(move |_| Ok(Some(returned.clone())));
        }

        fn with_latest(&mut self, version: &ScriptVersion) {
            let returned = version.clone();
            self.storage
                .expect_fetch_latest_version()
                .with(eq(version.script_id))
                .returning(move |_| Ok(Some(returned.clone())));
        }
    }

    fn user(id: Uuid) -> Actor {
        Actor {
            id,
            is_admin: false,
        }
    }

    fn admin() -> Actor {
        Actor {
            id: Uuid::now_v7(),
            is_admin: true,
        }
    }

    fn approved() -> Review {
        Review {
            status: ReviewStatus::Approved,
            note: String::new(),
            reviewed_by: None,
            reviewed_at: Some(time(1)),
        }
    }

    #[tokio::test]
    async fn upload_creates_the_script_and_a_pending_first_version_with_its_icon() {
        let id = Uuid::now_v7();
        let icon_id = Uuid::now_v7();
        let actor = user(Uuid::now_v7());
        let mut mocks = Mocks::new();
        mocks.uuids.expect_generate().return_const(id);
        mocks
            .icons
            .expect_create()
            .with(eq(b"png".to_vec()))
            .times(1)
            .returning(move |_| Ok(icon_id));
        mocks
            .storage
            .expect_insert_script()
            .with(eq(id), eq(actor.id), eq(time(5_000)))
            .times(1)
            .returning(|_, _, _| Ok(()));
        let expected = ScriptVersion {
            script_id: id,
            version: 1,
            content: FakeContent::new().with_icon_id(Some(icon_id)).build(),
            uploaded_by: Some(actor.id),
            uploaded_at: time(5_000),
            review: Review::pending(),
        };
        mocks
            .storage
            .expect_insert_version()
            .with(eq(expected))
            .times(1)
            .returning(|_| Ok(()));
        let transactor = Arc::new(FakeTransactor::new());

        let created = mocks
            .service(transactor.clone())
            .upload(Upload {
                actor,
                content: FakeContent::new().build(),
                icon: Some(b"png".to_vec()),
            })
            .await
            .unwrap();

        assert_eq!(created, id);
        assert_eq!(transactor.commits(), 1);
    }

    #[tokio::test]
    async fn upload_refuses_invalid_content() {
        let mut content = FakeContent::new().build();
        content.name.clear();

        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .upload(Upload {
                actor: user(Uuid::now_v7()),
                content,
                icon: None,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, ScriptsError::InvalidInput(message) if message.contains("name")));
    }

    #[tokio::test]
    async fn publishing_a_new_name_creates_a_pending_script() {
        let id = Uuid::now_v7();
        let actor = user(Uuid::now_v7());
        let mut mocks = Mocks::new();
        mocks.uuids.expect_generate().return_const(id);
        mocks
            .storage
            .expect_find_owned_by_name()
            .with(eq(actor.id), eq("Example".to_string()))
            .times(1)
            .returning(|_, _| Ok(None));
        mocks
            .storage
            .expect_insert_script()
            .with(eq(id), eq(actor.id), eq(time(5_000)))
            .times(1)
            .returning(|_, _, _| Ok(()));
        mocks
            .storage
            .expect_insert_version()
            .withf(move |version| {
                version.script_id == id
                    && version.version == 1
                    && version.review.status == ReviewStatus::Pending
            })
            .times(1)
            .returning(|_| Ok(()));
        let transactor = Arc::new(FakeTransactor::new());

        let published = mocks
            .service(transactor.clone())
            .publish(Publish {
                actor,
                content: FakeContent::new().build(),
                icon: None,
            })
            .await
            .unwrap();

        assert_eq!(
            published,
            Published {
                script_id: id,
                version: 1,
                status: ReviewStatus::Pending,
                changed: true,
            }
        );
        assert_eq!(transactor.commits(), 1);
    }

    #[tokio::test]
    async fn publishing_changed_content_adds_a_version_to_the_owners_script() {
        let actor = user(Uuid::now_v7());
        let script_id = Uuid::now_v7();
        let icon_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_find_owned_by_name()
            .returning(move |_, _| Ok(Some(script_id)));
        mocks.with_latest(
            &FakeScriptVersion::new(script_id)
                .with_version(2)
                .with_content(FakeContent::new().with_icon_id(Some(icon_id)).build())
                .with_review(approved())
                .build(),
        );
        mocks
            .storage
            .expect_supersede_pending()
            .times(1)
            .returning(|_| Ok(0));
        mocks
            .storage
            .expect_insert_version()
            .withf(move |version| {
                version.version == 3
                    && version.content.icon_id == Some(icon_id)
                    && version.content.description == "Changed."
            })
            .times(1)
            .returning(|_| Ok(()));
        let mut content = FakeContent::new().build();
        content.description = "Changed.".to_string();

        let published = mocks
            .service(Arc::new(FakeTransactor::new()))
            .publish(Publish {
                actor,
                content,
                icon: None,
            })
            .await
            .unwrap();

        assert_eq!(
            published,
            Published {
                script_id,
                version: 3,
                status: ReviewStatus::Pending,
                changed: true,
            }
        );
    }

    #[tokio::test]
    async fn publishing_the_same_content_and_icon_again_adds_nothing() {
        let actor = user(Uuid::now_v7());
        let script_id = Uuid::now_v7();
        let icon_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        mocks
            .icons
            .expect_create()
            .with(eq(b"png".to_vec()))
            .returning(move |_| Ok(icon_id));
        mocks
            .storage
            .expect_find_owned_by_name()
            .returning(move |_, _| Ok(Some(script_id)));
        mocks.with_latest(
            &FakeScriptVersion::new(script_id)
                .with_version(4)
                .with_content(FakeContent::new().with_icon_id(Some(icon_id)).build())
                .with_review(approved())
                .build(),
        );
        mocks.storage.expect_supersede_pending().never();
        mocks.storage.expect_insert_version().never();

        let published = mocks
            .service(Arc::new(FakeTransactor::new()))
            .publish(Publish {
                actor,
                content: FakeContent::new().build(),
                icon: Some(b"png".to_vec()),
            })
            .await
            .unwrap();

        assert_eq!(
            published,
            Published {
                script_id,
                version: 4,
                status: ReviewStatus::Approved,
                changed: false,
            }
        );
    }

    #[tokio::test]
    async fn publish_refuses_invalid_content_before_touching_anything() {
        let mut content = FakeContent::new().build();
        content.source.clear();

        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .publish(Publish {
                actor: admin(),
                content,
                icon: None,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, ScriptsError::InvalidInput(_)), "{err:?}");
    }

    #[tokio::test]
    async fn the_owner_uploads_a_version_superseding_the_pending_one_and_keeping_the_icon() {
        let owner = Uuid::now_v7();
        let script = FakeScript::new().with_owner(owner, "jane").build();
        let icon_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        mocks.with_script(&script);
        mocks.with_latest(
            &FakeScriptVersion::new(script.id)
                .with_version(3)
                .with_content(FakeContent::new().with_icon_id(Some(icon_id)).build())
                .build(),
        );
        let mut sequence = mockall::Sequence::new();
        mocks
            .storage
            .expect_supersede_pending()
            .with(eq(script.id))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Ok(1));
        mocks
            .storage
            .expect_insert_version()
            .withf(move |version| {
                version.version == 4
                    && version.content.icon_id == Some(icon_id)
                    && version.review.status == ReviewStatus::Pending
            })
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Ok(()));

        let version = mocks
            .service(Arc::new(FakeTransactor::new()))
            .upload_version(UploadVersion {
                actor: user(owner),
                script_id: script.id,
                content: FakeContent::new().build(),
                icon: None,
            })
            .await
            .unwrap();

        assert_eq!(version, 4);
    }

    #[tokio::test]
    async fn someone_else_cant_upload_a_version() {
        let script = FakeScript::new().build();
        let mut mocks = Mocks::new();
        mocks.with_script(&script);
        let transactor = Arc::new(FakeTransactor::new());

        let err = mocks
            .service(transactor.clone())
            .upload_version(UploadVersion {
                actor: user(Uuid::now_v7()),
                script_id: script.id,
                content: FakeContent::new().build(),
                icon: None,
            })
            .await
            .unwrap_err();

        assert!(matches!(err, ScriptsError::NotAllowed(_)));
        assert_eq!(transactor.rollbacks(), 1);
    }

    #[tokio::test]
    async fn an_admin_approves_the_latest_pending_version() {
        let actor = admin();
        let script_id = Uuid::now_v7();
        let mut mocks = Mocks::new();
        mocks.with_latest(&FakeScriptVersion::new(script_id).with_version(2).build());
        let expected = Review {
            status: ReviewStatus::Approved,
            note: "nice".to_string(),
            reviewed_by: Some(actor.id),
            reviewed_at: Some(time(5_000)),
        };
        mocks
            .storage
            .expect_set_review()
            .with(eq(script_id), eq(2), eq(expected))
            .times(1)
            .returning(|_, _, _| Ok(true));

        mocks
            .service(Arc::new(FakeTransactor::new()))
            .review(ReviewVersion {
                actor,
                script_id,
                version: 2,
                decision: Decision::Approve,
                note: " nice ".to_string(),
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn only_admins_review() {
        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .review(ReviewVersion {
                actor: user(Uuid::now_v7()),
                script_id: Uuid::now_v7(),
                version: 1,
                decision: Decision::Approve,
                note: String::new(),
            })
            .await
            .unwrap_err();

        assert!(matches!(err, ScriptsError::NotAllowed(_)));
    }

    #[tokio::test]
    async fn rejecting_needs_a_note() {
        let err = Mocks::new()
            .service(Arc::new(FakeTransactor::new()))
            .review(ReviewVersion {
                actor: admin(),
                script_id: Uuid::now_v7(),
                version: 1,
                decision: Decision::Reject,
                note: "  ".to_string(),
            })
            .await
            .unwrap_err();

        assert!(matches!(err, ScriptsError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn an_older_or_already_reviewed_version_cant_be_reviewed() {
        for latest in [
            FakeScriptVersion::new(Uuid::now_v7())
                .with_version(2)
                .build(),
            FakeScriptVersion::new(Uuid::now_v7())
                .with_review(approved())
                .build(),
        ] {
            let mut mocks = Mocks::new();
            mocks.with_latest(&latest);

            let err = mocks
                .service(Arc::new(FakeTransactor::new()))
                .review(ReviewVersion {
                    actor: admin(),
                    script_id: latest.script_id,
                    version: 1,
                    decision: Decision::Approve,
                    note: String::new(),
                })
                .await
                .unwrap_err();

            assert!(matches!(err, ScriptsError::NotAllowed(_)));
        }
    }

    #[tokio::test]
    async fn the_owner_or_an_admin_deletes_a_script_but_nobody_else() {
        let owner = Uuid::now_v7();
        let script = FakeScript::new().with_owner(owner, "jane").build();
        for (actor, allowed) in [
            (user(owner), true),
            (admin(), true),
            (user(Uuid::now_v7()), false),
        ] {
            let mut mocks = Mocks::new();
            mocks.with_script(&script);
            if allowed {
                mocks
                    .storage
                    .expect_delete()
                    .with(eq(script.id))
                    .times(1)
                    .returning(|_| Ok(true));
            }

            let result = mocks
                .service(Arc::new(FakeTransactor::new()))
                .delete(DeleteScript {
                    actor,
                    script_id: script.id,
                })
                .await;

            assert_eq!(result.is_ok(), allowed);
        }
    }

    #[tokio::test]
    async fn details_hide_review_notes_from_everyone_but_managers() {
        let owner = Uuid::now_v7();
        let script = FakeScript::new().with_owner(owner, "jane").build();
        for (viewer, can_manage) in [(None, false), (Some(user(owner)), true)] {
            let mut mocks = Mocks::new();
            let listed = script.clone();
            mocks.storage.expect_list().returning(move |_, _| {
                Ok(vec![(
                    listed.clone(),
                    version_summary(1, ReviewStatus::Rejected),
                    None,
                )])
            });
            mocks.storage.expect_list_versions().returning(|_| {
                let mut rejected = version_summary(1, ReviewStatus::Rejected);
                rejected.note = "broken".to_string();
                Ok(vec![rejected])
            });

            let details = mocks
                .service(Arc::new(FakeTransactor::new()))
                .details(viewer, script.id)
                .await
                .unwrap()
                .unwrap();

            assert_eq!(details.can_manage, can_manage);
            assert_eq!(details.versions[0].note.is_empty(), !can_manage);
            assert_eq!(details.summary.status, ListingStatus::Rejected);
        }
    }

    fn import(approved: bool) -> ImportScript {
        ImportScript {
            script_id: Uuid::now_v7(),
            version: 7,
            approved,
            content: FakeContent::new().build(),
            owner_id: Uuid::now_v7(),
            last_updated: time(3_000),
        }
    }

    #[tokio::test]
    async fn import_keeps_the_id_and_version_and_approves_public_scripts() {
        let input = import(true);
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_fetch_script()
            .with(eq(input.script_id))
            .returning(|_| Ok(None));
        mocks
            .storage
            .expect_insert_script()
            .with(eq(input.script_id), eq(input.owner_id), eq(time(3_000)))
            .times(1)
            .returning(|_, _, _| Ok(()));
        let owner_id = input.owner_id;
        mocks
            .storage
            .expect_insert_version()
            .withf(move |version| {
                version.version == 7
                    && version.review.status == ReviewStatus::Approved
                    && version.review.reviewed_by == Some(owner_id)
                    && version.review.reviewed_at == Some(time(3_000))
            })
            .times(1)
            .returning(|_| Ok(()));

        let imported = mocks
            .service(Arc::new(FakeTransactor::new()))
            .import(input)
            .await
            .unwrap();

        assert!(imported);
    }

    #[tokio::test]
    async fn import_leaves_private_scripts_pending() {
        let mut mocks = Mocks::new();
        mocks.storage.expect_fetch_script().returning(|_| Ok(None));
        mocks
            .storage
            .expect_insert_script()
            .returning(|_, _, _| Ok(()));
        mocks
            .storage
            .expect_insert_version()
            .withf(|version| version.review == Review::pending())
            .times(1)
            .returning(|_| Ok(()));

        assert!(
            mocks
                .service(Arc::new(FakeTransactor::new()))
                .import(import(false))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn import_skips_a_script_already_here() {
        let input = import(true);
        let mut mocks = Mocks::new();
        mocks
            .storage
            .expect_fetch_script()
            .returning(|_| Ok(Some(FakeScript::new().build())));

        let imported = mocks
            .service(Arc::new(FakeTransactor::new()))
            .import(input)
            .await
            .unwrap();

        assert!(!imported);
    }

    fn version_summary(version: u64, status: ReviewStatus) -> VersionSummary {
        VersionSummary {
            version,
            name: "X".to_string(),
            short_description: String::new(),
            script_type: "scraper".to_string(),
            icon_id: None,
            uploaded_at: time(1),
            status,
            note: String::new(),
            reviewed_at: None,
        }
    }

    #[test]
    fn listing_status_reflects_the_live_and_latest_versions() {
        use ReviewStatus::*;
        let approved_v1 = version_summary(1, Approved);
        let cases = [
            (version_summary(1, Pending), None, ListingStatus::Pending),
            (version_summary(1, Rejected), None, ListingStatus::Rejected),
            (
                approved_v1.clone(),
                Some(&approved_v1),
                ListingStatus::Approved,
            ),
            (
                version_summary(2, Pending),
                Some(&approved_v1),
                ListingStatus::UpdatePending,
            ),
            (
                version_summary(2, Rejected),
                Some(&approved_v1),
                ListingStatus::Approved,
            ),
        ];
        for (latest, live, expected) in cases {
            assert_eq!(listing_status(&latest, live), expected, "{latest:?}");
        }
    }

    #[tokio::test]
    async fn an_approved_version_is_public() {
        let version = FakeScriptVersion::new(Uuid::now_v7())
            .with_review(approved())
            .build();
        let mut mocks = Mocks::new();
        let returned = version.clone();
        mocks
            .storage
            .expect_fetch_version()
            .returning(move |_, _| Ok(Some(returned.clone())));

        let fetched = mocks
            .service(Arc::new(FakeTransactor::new()))
            .fetch_version(None, version.script_id, 1)
            .await
            .unwrap();

        assert_eq!(fetched.version, version);
        assert!(!fetched.can_review);
    }

    #[tokio::test]
    async fn an_unapproved_version_is_only_shown_to_its_owner_and_admins() {
        let owner = Uuid::now_v7();
        let script = FakeScript::new().with_owner(owner, "jane").build();
        let version = FakeScriptVersion::new(script.id).build();
        for (viewer, shown) in [
            (None, false),
            (Some(user(Uuid::now_v7())), false),
            (Some(user(owner)), true),
            (Some(admin()), true),
        ] {
            let mut mocks = Mocks::new();
            mocks.with_script(&script);
            mocks.with_latest(&version);
            let returned = version.clone();
            mocks
                .storage
                .expect_fetch_version()
                .returning(move |_, _| Ok(Some(returned.clone())));

            let result = mocks
                .service(Arc::new(FakeTransactor::new()))
                .fetch_version(viewer, script.id, 1)
                .await;

            match result {
                Ok(details) => {
                    assert!(shown, "{viewer:?} saw it");
                    assert_eq!(
                        details.can_review,
                        viewer.is_some_and(|viewer| viewer.is_admin)
                    );
                }
                Err(ScriptsError::NotFound) => assert!(!shown, "{viewer:?} didn't see it"),
                Err(err) => panic!("unexpected error: {err:?}"),
            }
        }
    }
}
