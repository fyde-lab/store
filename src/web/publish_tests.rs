//! API tokens and the publish API, end to end.

use axum::http::{StatusCode, header};
use serde_json::Value;

use super::tests::TestApp;

const MANIFEST: &[u8] =
    br#"{"name": "Ameli", "short_description": "short", "description": "long"}"#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nx";

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

/// Creates a token named `name` from the tokens page, returning its value.
async fn create_token(app: &TestApp, session: &str, name: &str) -> String {
    let answer = app
        .post("/my/tokens", &[("name", name)], Some(session))
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        answer.headers.get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let start = answer.body.find("fst_").expect("the new token is shown");
    answer.body[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

async fn publish(app: &TestApp, token: &str, source: &[u8]) -> Value {
    let answer = app
        .publish(
            &[
                ("manifest", "manifest.json", MANIFEST),
                ("script", "script.lua", source),
                ("icon", "logo.png", PNG),
            ],
            Some(token),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    json(&answer.body)
}

#[tokio::test]
async fn a_token_publishes_new_scripts_and_versions_pending_review() {
    let app = TestApp::new().await;
    let _admin = app.register("alice").await;
    let author = app.register("bob").await;
    let token = create_token(&app, &author, "laptop").await;

    let first = publish(&app, &token, b"return 1").await;
    let again = publish(&app, &token, b"return 1").await;
    let changed = publish(&app, &token, b"return 2").await;

    assert_eq!(first["version"], 1);
    assert_eq!(first["status"], "pending");
    assert_eq!(first["changed"], true);
    let id = first["id"].as_str().unwrap();
    assert_eq!(
        first["url"],
        format!("https://store.example.com/scripts/{id}")
    );
    assert_eq!(again["id"], id);
    assert_eq!(again["version"], 1);
    assert_eq!(again["changed"], false);
    assert_eq!(changed["id"], id);
    assert_eq!(changed["version"], 2);
    assert_eq!(changed["changed"], true);
    // Bob owns it, and nothing is served before an admin approves it.
    let mine = app.get("/my/scripts", Some(&author)).await;
    assert!(mine.body.contains("Ameli"), "{}", mine.body);
    let live = app.get("/api/v1/scripts", None).await;
    assert_eq!(json(&live.body)["scripts"], Value::Array(Vec::new()));
}

#[tokio::test]
async fn publishing_needs_a_valid_token() {
    let app = TestApp::new().await;
    let alice = app.register("alice").await;
    let files = [
        ("manifest", "manifest.json", MANIFEST),
        ("script", "script.lua", b"return 1".as_slice()),
    ];

    let without = app.publish(&files, None).await;
    let unknown = app.publish(&files, Some("fst_nope")).await;
    // A session token isn't an API token.
    let session = app.publish(&files, Some(&alice)).await;

    for answer in [without, unknown, session] {
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
        assert!(json(&answer.body)["error"].is_string());
    }
}

#[tokio::test]
async fn an_invalid_upload_is_explained() {
    let app = TestApp::new().await;
    let alice = app.register("alice").await;
    let token = create_token(&app, &alice, "ci").await;

    let missing = app
        .publish(&[("manifest", "manifest.json", MANIFEST)], Some(&token))
        .await;
    let invalid = app
        .publish(
            &[
                ("manifest", "manifest.json", br#"{"name": ""}"#.as_slice()),
                ("script", "script.lua", b"return 1"),
            ],
            Some(&token),
        )
        .await;

    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        json(&missing.body)["error"]
            .as_str()
            .unwrap()
            .contains("script.lua")
    );
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        json(&invalid.body)["error"]
            .as_str()
            .unwrap()
            .contains("name")
    );
}

#[tokio::test]
async fn tokens_are_listed_stored_as_digests_and_revoked() {
    let app = TestApp::new().await;
    let alice = app.register("alice").await;
    let bob = app.register("bob").await;
    let token = create_token(&app, &alice, "workstation-7").await;
    publish(&app, &token, b"return 1").await;
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM api_tokens")
        .fetch_one(app.db.pool())
        .await
        .unwrap();
    let stored: String = sqlx::query_scalar("SELECT token_digest FROM api_tokens")
        .fetch_one(app.db.pool())
        .await
        .unwrap();

    let page = app.get("/my/tokens", Some(&alice)).await;
    let others = app.get("/my/tokens", Some(&bob)).await;
    let by_bob = app
        .post(&format!("/my/tokens/{id}/revoke"), &[], Some(&bob))
        .await;
    let by_alice = app
        .post(&format!("/my/tokens/{id}/revoke"), &[], Some(&alice))
        .await;
    let after = app
        .publish(
            &[
                ("manifest", "manifest.json", MANIFEST),
                ("script", "script.lua", b"return 1"),
            ],
            Some(&token),
        )
        .await;

    assert_ne!(stored, token);
    assert!(page.body.contains("workstation-7"));
    assert!(!page.body.contains(&token), "a token is only shown once");
    assert!(!page.body.contains("never"), "its use is recorded");
    assert!(!others.body.contains("workstation-7"));
    assert_eq!(by_bob.status, StatusCode::NOT_FOUND);
    assert_eq!(by_alice.status, StatusCode::SEE_OTHER);
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_blank_token_name_is_explained() {
    let app = TestApp::new().await;
    let alice = app.register("alice").await;

    let answer = app
        .post("/my/tokens", &[("name", "  ")], Some(&alice))
        .await;

    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("class=\"error\""), "{}", answer.body);
}

#[tokio::test]
async fn deleting_a_user_revokes_its_tokens() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let bob = app.register("bob").await;
    let token = create_token(&app, &bob, "laptop").await;
    let bob_id = app.user_id("bob").await;

    app.post(&format!("/admin/users/{bob_id}/delete"), &[], Some(&admin))
        .await;
    let answer = app
        .publish(
            &[
                ("manifest", "manifest.json", MANIFEST),
                ("script", "script.lua", b"return 1"),
            ],
            Some(&token),
        )
        .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
}
