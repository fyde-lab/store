use std::sync::Arc;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::storage_postgres::IconsStorage;
use super::{Icon, IconsError, IconsService, MAX_ICON_SIZE, Result, image_type};
use crate::tools::clock::ClockProvider;
use crate::tools::transactor::Transactor;
use crate::tools::uuid::UuidProvider;

pub struct DefaultIconsService {
    storage: Arc<dyn IconsStorage>,
    transactor: Arc<dyn Transactor>,
    uuids: Arc<dyn UuidProvider>,
    clock: Arc<dyn ClockProvider>,
}

impl DefaultIconsService {
    pub fn new(
        storage: Arc<dyn IconsStorage>,
        transactor: Arc<dyn Transactor>,
        uuids: Arc<dyn UuidProvider>,
        clock: Arc<dyn ClockProvider>,
    ) -> Self {
        Self {
            storage,
            transactor,
            uuids,
            clock,
        }
    }
}

fn checksum(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[async_trait]
impl IconsService for DefaultIconsService {
    async fn create(&self, content: Vec<u8>) -> Result<Uuid> {
        if content.len() > MAX_ICON_SIZE {
            return Err(IconsError::InvalidInput(format!(
                "must be at most {MAX_ICON_SIZE} bytes"
            )));
        }
        if image_type(&content).is_none() {
            return Err(IconsError::InvalidInput(
                "must be a PNG, JPEG or WebP image".to_string(),
            ));
        }
        let checksum = checksum(&content);
        // Look-up and insert in one unit of work, so the same image uploaded
        // twice at once can't be inserted twice.
        self.transactor
            .transaction(async {
                if let Some(id) = self.storage.find_by_checksum(&checksum).await? {
                    return Ok(id);
                }
                let icon = Icon {
                    id: self.uuids.generate(),
                    content,
                    checksum: checksum.clone(),
                    created_at: self.clock.now(),
                };
                self.storage.insert(&icon).await?;
                Ok(icon.id)
            })
            .await
    }

    async fn fetch(&self, id: Uuid) -> Result<Option<Icon>> {
        self.storage.fetch(id).await
    }

    async fn import(&self, icon: Icon) -> Result<Uuid> {
        // Recomputed: the server's checksum is the same digest, but nothing
        // here takes it on trust.
        let icon = Icon {
            checksum: checksum(&icon.content),
            ..icon
        };
        self.transactor
            .transaction(async {
                if self.storage.fetch(icon.id).await?.is_some() {
                    return Ok(icon.id);
                }
                if let Some(existing) = self.storage.find_by_checksum(&icon.checksum).await? {
                    return Ok(existing);
                }
                self.storage.insert(&icon).await?;
                Ok(icon.id)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use mockall::predicate::eq;

    use super::*;
    use crate::domains::icons::models::fake_png;
    use crate::domains::icons::storage_postgres::MockIconsStorage;
    use crate::testing::time;
    use crate::tools::clock::MockClockProvider;
    use crate::tools::transactor::FakeTransactor;
    use crate::tools::uuid::MockUuidProvider;

    fn service(
        storage: MockIconsStorage,
        uuids: MockUuidProvider,
        clock: MockClockProvider,
    ) -> DefaultIconsService {
        DefaultIconsService::new(
            Arc::new(storage),
            Arc::new(FakeTransactor::new()),
            Arc::new(uuids),
            Arc::new(clock),
        )
    }

    #[tokio::test]
    async fn create_stores_a_new_image() {
        let id = Uuid::now_v7();
        let content = fake_png(b"x");
        let mut storage = MockIconsStorage::new();
        storage
            .expect_find_by_checksum()
            .with(eq(checksum(&content)))
            .returning(|_| Ok(None));
        let expected = Icon {
            id,
            content: content.clone(),
            checksum: checksum(&content),
            created_at: time(1_000),
        };
        storage
            .expect_insert()
            .with(eq(expected))
            .times(1)
            .returning(|_| Ok(()));
        let mut uuids = MockUuidProvider::new();
        uuids.expect_generate().return_const(id);
        let mut clock = MockClockProvider::new();
        clock.expect_now().return_const(time(1_000));

        let created = service(storage, uuids, clock)
            .create(content)
            .await
            .unwrap();

        assert_eq!(created, id);
    }

    #[tokio::test]
    async fn create_reuses_an_identical_image() {
        let existing = Uuid::now_v7();
        let mut storage = MockIconsStorage::new();
        storage
            .expect_find_by_checksum()
            .returning(move |_| Ok(Some(existing)));

        let created = service(storage, MockUuidProvider::new(), MockClockProvider::new())
            .create(fake_png(b"x"))
            .await
            .unwrap();

        assert_eq!(created, existing);
    }

    #[tokio::test]
    async fn create_refuses_what_isnt_a_supported_image() {
        let err = service(
            MockIconsStorage::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
        )
        .create(b"<svg/>".to_vec())
        .await
        .unwrap_err();

        assert!(matches!(err, IconsError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn import_keeps_the_servers_id() {
        let icon = Icon {
            id: Uuid::now_v7(),
            content: fake_png(b"x"),
            checksum: "whatever the server said".to_string(),
            created_at: time(1_000),
        };
        let mut storage = MockIconsStorage::new();
        storage.expect_fetch().returning(|_| Ok(None));
        storage.expect_find_by_checksum().returning(|_| Ok(None));
        let expected = Icon {
            checksum: checksum(&icon.content),
            ..icon.clone()
        };
        storage
            .expect_insert()
            .with(eq(expected))
            .times(1)
            .returning(|_| Ok(()));

        let id = service(storage, MockUuidProvider::new(), MockClockProvider::new())
            .import(icon.clone())
            .await
            .unwrap();

        assert_eq!(id, icon.id);
    }

    #[tokio::test]
    async fn import_reuses_an_icon_with_the_same_bytes() {
        let existing = Uuid::now_v7();
        let mut storage = MockIconsStorage::new();
        storage.expect_fetch().returning(|_| Ok(None));
        storage
            .expect_find_by_checksum()
            .returning(move |_| Ok(Some(existing)));

        let id = service(storage, MockUuidProvider::new(), MockClockProvider::new())
            .import(Icon {
                id: Uuid::now_v7(),
                content: fake_png(b"x"),
                checksum: String::new(),
                created_at: time(1_000),
            })
            .await
            .unwrap();

        assert_eq!(id, existing);
    }

    #[tokio::test]
    async fn create_refuses_a_huge_image() {
        let err = service(
            MockIconsStorage::new(),
            MockUuidProvider::new(),
            MockClockProvider::new(),
        )
        .create(fake_png(&vec![0; MAX_ICON_SIZE]))
        .await
        .unwrap_err();

        assert!(matches!(err, IconsError::InvalidInput(_)));
    }
}
