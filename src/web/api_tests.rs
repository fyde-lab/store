//! The JSON API fyde-server reads, end to end.

use axum::http::StatusCode;
use serde_json::Value;
use uuid::Uuid;

use super::tests::TestApp;

async fn publish(app: &TestApp, author: &str, admin: &str, name: &str) -> Uuid {
    let manifest = format!(
        r#"{{"name": "{name}", "short_description": "short", "description": "long",
            "uses_browser": true, "allowed_domains": ["example.com"],
            "parameters": {{"otp": {{"label": "Code", "type": "string",
              "choices": [{{"value": "sms", "label": "SMS"}}]}}}}}}"#
    );
    let answer = app
        .upload(
            "/scripts",
            &[
                ("manifest", "manifest.json", manifest.as_bytes()),
                ("script", "script.lua", b"return 1"),
                ("icon", "logo.png", b"\x89PNG\r\n\x1a\nx"),
            ],
            author,
        )
        .await;
    let id: Uuid = answer
        .location
        .unwrap()
        .trim_start_matches("/scripts/")
        .parse()
        .unwrap();
    app.post(
        &format!("/scripts/{id}/versions/1/review"),
        &[("decision", "approve")],
        Some(admin),
    )
    .await;
    id
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

#[tokio::test]
async fn lists_only_approved_scripts_at_their_approved_version() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let author = app.register("bob").await;
    let id = publish(&app, &author, &admin, "Live").await;
    // An update waiting for review doesn't change what's served.
    app.upload(
        &format!("/scripts/{id}/versions"),
        &[
            (
                "manifest",
                "manifest.json",
                br#"{"name": "Live v2"}"#.as_slice(),
            ),
            ("script", "script.lua", b"return 2"),
        ],
        &author,
    )
    .await;
    // Never approved: not listed.
    app.upload(
        "/scripts",
        &[
            (
                "manifest",
                "manifest.json",
                br#"{"name": "Hidden"}"#.as_slice(),
            ),
            ("script", "script.lua", b"return 3"),
        ],
        &author,
    )
    .await;

    let answer = app.get("/api/v1/scripts", None).await;

    assert_eq!(answer.status, StatusCode::OK);
    let body = json(&answer.body);
    let scripts = body["scripts"].as_array().unwrap();
    assert_eq!(scripts.len(), 1);
    let script = &scripts[0];
    assert_eq!(script["id"], id.to_string());
    assert_eq!(script["name"], "Live");
    assert_eq!(script["version"], 1);
    assert_eq!(script["type"], "scraper");
    assert_eq!(script["uses_browser"], true);
    assert_eq!(script["allowed_domains"][0], "example.com");
    assert_eq!(script["parameters"]["otp"]["type"], "string");
    assert_eq!(script["parameters"]["otp"]["choices"][0]["value"], "sms");
    assert!(script["icon_id"].is_string());
    assert!(script["last_updated"].as_i64().unwrap() > 0);
    assert!(script.get("source").is_none());
}

#[tokio::test]
async fn fetches_an_approved_script_with_its_source() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let id = publish(&app, &admin, &admin, "Live").await;

    let answer = app.get(&format!("/api/v1/scripts/{id}"), None).await;

    assert_eq!(answer.status, StatusCode::OK);
    let script = json(&answer.body);
    assert_eq!(script["source"], "return 1");
    let icon = app
        .get(
            &format!("/api/v1/icons/{}", script["icon_id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(icon.status, StatusCode::OK);
}

#[tokio::test]
async fn a_script_without_an_approved_version_is_not_found() {
    let app = TestApp::new().await;
    let author = app.register("alice").await;
    let answer = app
        .upload(
            "/scripts",
            &[
                (
                    "manifest",
                    "manifest.json",
                    br#"{"name": "Hidden"}"#.as_slice(),
                ),
                ("script", "script.lua", b"return 3"),
            ],
            &author,
        )
        .await;
    let id = answer.location.unwrap().replace("/scripts/", "");

    for path in [
        format!("/api/v1/scripts/{id}"),
        format!("/api/v1/scripts/{}", Uuid::now_v7()),
    ] {
        let answer = app.get(&path, None).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        assert!(json(&answer.body)["error"].is_string());
    }
}

#[tokio::test]
async fn every_script_carries_the_url_of_its_exact_version() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let id = publish(&app, &admin, &admin, "Live").await;

    let listed = json(&app.get("/api/v1/scripts", None).await.body);
    let fetched = json(&app.get(&format!("/api/v1/scripts/{id}"), None).await.body);

    let url = format!("{}/api/v1/scripts/{id}/versions/1", super::tests::ORIGIN);
    assert_eq!(listed["scripts"][0]["url"], url);
    assert_eq!(fetched["url"], url);
}

#[tokio::test]
async fn serves_an_approved_version_for_good_even_once_a_newer_one_is() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let id = publish(&app, &admin, &admin, "Live").await;
    app.upload(
        &format!("/scripts/{id}/versions"),
        &[
            (
                "manifest",
                "manifest.json",
                br#"{"name": "Live"}"#.as_slice(),
            ),
            ("script", "script.lua", b"return 2"),
        ],
        &admin,
    )
    .await;
    app.post(
        &format!("/scripts/{id}/versions/2/review"),
        &[("decision", "approve")],
        Some(&admin),
    )
    .await;

    let first = app
        .get(&format!("/api/v1/scripts/{id}/versions/1"), None)
        .await;
    let second = app
        .get(&format!("/api/v1/scripts/{id}/versions/2"), None)
        .await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(json(&first.body)["source"], "return 1");
    assert_eq!(json(&first.body)["version"], 1);
    assert!(
        first.headers["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    assert_eq!(json(&second.body)["source"], "return 2");
}

#[tokio::test]
async fn a_version_that_isnt_approved_is_not_found() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let id = publish(&app, &admin, &admin, "Live").await;
    app.upload(
        &format!("/scripts/{id}/versions"),
        &[
            (
                "manifest",
                "manifest.json",
                br#"{"name": "Live"}"#.as_slice(),
            ),
            ("script", "script.lua", b"return 2"),
        ],
        &admin,
    )
    .await;

    for path in [
        format!("/api/v1/scripts/{id}/versions/2"),
        format!("/api/v1/scripts/{id}/versions/3"),
        format!("/api/v1/scripts/{}/versions/1", Uuid::now_v7()),
    ] {
        let answer = app.get(&path, None).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(json(&answer.body)["error"].is_string());
    }
}
