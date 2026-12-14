//! Publishing and reviewing scripts through the web UI, end to end.

use axum::http::{StatusCode, header};
use uuid::Uuid;

use super::tests::TestApp;

const SOURCE: &[u8] = b"return { run = function() return 'v1' end }";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake image";

fn manifest(name: &str) -> Vec<u8> {
    format!(
        r#"{{"name": "{name}", "short_description": "Fetches {name} bills",
            "allowed_domains": ["example.com"],
            "parameters": {{"username": {{"label": "Login", "type": "string", "required": true}}}}}}"#
    )
    .into_bytes()
}

impl TestApp {
    /// Uploads a new script named `name`, returning its id.
    async fn upload_script(&self, name: &str, session: &str) -> Uuid {
        let manifest = manifest(name);
        let answer = self
            .upload(
                "/scripts",
                &[
                    ("manifest", "manifest.json", &manifest),
                    ("script", "script.lua", SOURCE),
                    ("icon", "logo.png", PNG),
                ],
                session,
            )
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
        answer
            .location
            .unwrap()
            .trim_start_matches("/scripts/")
            .parse()
            .unwrap()
    }

    async fn upload_version(&self, id: Uuid, source: &[u8], session: &str) -> u16 {
        let manifest = manifest("Example");
        self.upload(
            &format!("/scripts/{id}/versions"),
            &[
                ("manifest", "manifest.json", &manifest),
                ("script", "script.lua", source),
                ("icon", "", b""),
            ],
            session,
        )
        .await
        .status
        .as_u16()
    }

    async fn review(
        &self,
        id: Uuid,
        version: u64,
        decision: &str,
        note: &str,
        session: &str,
    ) -> u16 {
        self.post(
            &format!("/scripts/{id}/versions/{version}/review"),
            &[("decision", decision), ("note", note)],
            Some(session),
        )
        .await
        .status
        .as_u16()
    }
}

#[tokio::test]
async fn an_upload_waits_for_review_before_being_public() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let author = app.register("bob").await;

    let id = app.upload_script("Example", &author).await;

    let listing = app.get("/", None).await;
    assert_eq!(listing.status, StatusCode::OK);
    assert!(listing.body.contains("Example"));
    assert!(listing.body.contains("Pending review"));
    let path = format!("/scripts/{id}/versions/1");
    assert_eq!(app.get(&path, None).await.status, StatusCode::NOT_FOUND);
    let stranger = app.register("carol").await;
    assert_eq!(
        app.get(&path, Some(&stranger)).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(
        app.get(&path, Some(&author))
            .await
            .body
            .contains("return { run")
    );

    let queue = app.get("/admin/reviews", Some(&admin)).await;
    assert!(queue.body.contains("Example") && queue.body.contains("new script"));
    let page = app.get(&path, Some(&admin)).await;
    assert!(page.body.contains("Approve"));
    assert_eq!(app.review(id, 1, "approve", "", &admin).await, 303);

    let listing = app.get("/", None).await;
    assert!(listing.body.contains("Approved"));
    assert!(listing.body.contains("/icons/"));
    let public = app.get(&path, None).await;
    assert_eq!(public.status, StatusCode::OK);
    assert!(public.body.contains("return { run"));
    assert!(!public.body.contains("Approve</button>"));
    assert!(
        !app.get("/admin/reviews", Some(&admin))
            .await
            .body
            .contains("Example")
    );
}

#[tokio::test]
async fn an_update_keeps_the_approved_version_live_until_reviewed() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let author = app.register("bob").await;
    let id = app.upload_script("Example", &author).await;
    app.review(id, 1, "approve", "", &admin).await;

    assert_eq!(app.upload_version(id, b"return 'v2'", &author).await, 303);
    let listing = app.get("/", None).await;
    assert!(listing.body.contains("Approved · update pending review"));
    assert!(listing.body.contains("v1"));

    // Uploading again replaces the unreviewed v2.
    assert_eq!(app.upload_version(id, b"return 'v3'", &author).await, 303);
    let page = app.get(&format!("/scripts/{id}"), Some(&author)).await;
    assert!(page.body.contains("superseded"));

    assert_eq!(app.review(id, 2, "approve", "", &admin).await, 403);
    assert_eq!(app.review(id, 3, "reject", "  ", &admin).await, 422);
    assert_eq!(
        app.review(id, 3, "reject", "Logs the password", &admin)
            .await,
        303
    );

    let listing = app.get("/", None).await;
    assert!(listing.body.contains(">Approved<"), "{}", listing.body);
    let mine = app.get(&format!("/scripts/{id}"), Some(&author)).await;
    assert!(mine.body.contains("Logs the password"));
    let public = app.get(&format!("/scripts/{id}"), None).await;
    assert!(!public.body.contains("Logs the password"));
}

#[tokio::test]
async fn only_admins_review_and_only_owners_or_admins_manage() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let author = app.register("bob").await;
    let stranger = app.register("carol").await;
    let id = app.upload_script("Example", &author).await;

    assert_eq!(app.review(id, 1, "approve", "", &author).await, 403);
    assert_eq!(app.upload_version(id, b"return 2", &stranger).await, 403);
    assert_eq!(
        app.get(&format!("/scripts/{id}/versions/new"), Some(&stranger))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let deleted = app
        .post(&format!("/scripts/{id}/delete"), &[], Some(&stranger))
        .await;
    assert_eq!(deleted.status, StatusCode::FORBIDDEN);

    // An admin manages any script.
    assert_eq!(app.upload_version(id, b"return 2", &admin).await, 303);
    let deleted = app
        .post(&format!("/scripts/{id}/delete"), &[], Some(&admin))
        .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(
        app.get(&format!("/scripts/{id}"), None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_owner_deletes_its_script() {
    let app = TestApp::new().await;
    app.register("alice").await;
    let author = app.register("bob").await;
    let id = app.upload_script("Example", &author).await;
    assert!(
        app.get("/my/scripts", Some(&author))
            .await
            .body
            .contains("Example")
    );

    let deleted = app
        .post(&format!("/scripts/{id}/delete"), &[], Some(&author))
        .await;

    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert!(
        !app.get("/my/scripts", Some(&author))
            .await
            .body
            .contains("Example")
    );
}

#[tokio::test]
async fn uploads_explain_what_is_wrong() {
    let app = TestApp::new().await;
    let author = app.register("alice").await;

    let answer = app
        .upload(
            "/scripts",
            &[
                ("manifest", "manifest.json", b"{\"name\": \"\"}"),
                ("script", "script.lua", SOURCE),
            ],
            &author,
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("name: must be 1 to 128 characters long"),
        "{}",
        answer.body
    );

    let manifest = manifest("Example");
    let answer = app
        .upload(
            "/scripts",
            &[
                ("manifest", "manifest.json", &manifest),
                ("script", "script.lua", SOURCE),
                ("icon", "logo.svg", b"<svg/>"),
            ],
            &author,
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("icon: must be a PNG, JPEG or WebP image")
    );

    let answer = app
        .upload(
            "/scripts",
            &[("manifest", "manifest.json", &manifest)],
            &author,
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("script.lua is missing"));
}

#[tokio::test]
async fn uploading_needs_an_account() {
    let app = TestApp::new().await;

    let answer = app.get("/scripts/new", None).await;

    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(answer.location.as_deref(), Some("/login"));
}

#[tokio::test]
async fn icons_are_served_typed_and_cacheable() {
    let app = TestApp::new().await;
    let author = app.register("alice").await;
    app.upload_script("Example", &author).await;
    let icon_id: Uuid = sqlx::query_scalar("SELECT id FROM icons")
        .fetch_one(app.db.pool())
        .await
        .unwrap();

    let answer = app.get(&format!("/icons/{icon_id}"), None).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.headers.get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert!(
        answer
            .headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("immutable")
    );
}

#[tokio::test]
async fn a_deleted_users_scripts_go_to_the_admin_who_deleted_it() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let author = app.register("bob").await;
    let id = app.upload_script("Example", &author).await;
    let bob_id = app.user_id("bob").await;

    app.post(&format!("/admin/users/{bob_id}/delete"), &[], Some(&admin))
        .await;

    let page = app.get(&format!("/scripts/{id}"), None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("by alice"));
}
