//! The web UI driven end to end: real services on a throwaway database,
//! requests sent to the router as a browser would.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use super::WebConfig;
use crate::domains::sessions::token_digest;
use crate::tools::postgres::TestDatabase;

pub(crate) const ORIGIN: &str = "https://store.example.com";

pub(crate) struct TestApp {
    pub db: TestDatabase,
    router: Router,
}

pub(crate) struct Answer {
    pub status: StatusCode,
    pub location: Option<String>,
    /// The session token the answer set, if any.
    pub session: Option<String>,
    pub headers: axum::http::HeaderMap,
    pub body: String,
}

impl TestApp {
    pub async fn new() -> Self {
        let db = TestDatabase::create().await.unwrap();
        let router = crate::app(
            db.pool().clone(),
            WebConfig::from_public_url(ORIGIN).unwrap(),
        )
        .unwrap();
        Self { db, router }
    }

    pub async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let location = headers
            .get(header::LOCATION)
            .map(|value| value.to_str().unwrap().to_string());
        let session = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().unwrap())
            .find_map(|cookie| cookie.strip_prefix("fyde_store_session="))
            .map(|rest| rest.split(';').next().unwrap().to_string())
            .filter(|token| !token.is_empty());
        let body = response.into_body().collect().await.unwrap().to_bytes();
        Answer {
            status,
            location,
            session,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    pub async fn get(&self, path: &str, session: Option<&str>) -> Answer {
        let mut request = Request::get(path);
        if let Some(token) = session {
            request = request.header(header::COOKIE, format!("fyde_store_session={token}"));
        }
        self.send(request.body(Body::empty()).unwrap()).await
    }

    /// Posts `form` from the store's own pages.
    pub async fn post(&self, path: &str, form: &[(&str, &str)], session: Option<&str>) -> Answer {
        self.post_from(path, form, session, ORIGIN).await
    }

    pub async fn post_from(
        &self,
        path: &str,
        form: &[(&str, &str)],
        session: Option<&str>,
        origin: &str,
    ) -> Answer {
        let body = form
            .iter()
            .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        let mut request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::ORIGIN, origin);
        if let Some(token) = session {
            request = request.header(header::COOKIE, format!("fyde_store_session={token}"));
        }
        self.send(request.body(Body::from(body)).unwrap()).await
    }

    /// Registers `username`, returning its session token.
    pub async fn register(&self, username: &str) -> String {
        let answer = self
            .post(
                "/register",
                &[("username", username), ("password", "a long password")],
                None,
            )
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
        answer.session.unwrap()
    }

    /// Uploads `files` (name, file name, content) as a multipart form to
    /// `path`.
    pub async fn upload(&self, path: &str, files: &[(&str, &str, &[u8])], session: &str) -> Answer {
        let (content_type, body) = multipart(files);
        let request = Request::post(path)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, format!("fyde_store_session={session}"))
            .body(Body::from(body))
            .unwrap();
        self.send(request).await
    }

    /// Posts `files` to the publish API as a program would: no cookie, no
    /// `Origin`, and `token` (if any) as a bearer token.
    pub async fn publish(&self, files: &[(&str, &str, &[u8])], token: Option<&str>) -> Answer {
        let (content_type, body) = multipart(files);
        let mut request =
            Request::post("/api/v1/publish").header(header::CONTENT_TYPE, content_type);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        self.send(request.body(Body::from(body)).unwrap()).await
    }

    pub async fn user_id(&self, username: &str) -> uuid::Uuid {
        sqlx::query_scalar("SELECT id FROM users WHERE username = $1")
            .bind(username)
            .fetch_one(self.db.pool())
            .await
            .unwrap()
    }
}

/// `files` (name, file name, content) as a multipart form: its content type
/// and body.
fn multipart(files: &[(&str, &str, &[u8])]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "fyde-store-test-boundary";
    let mut body = Vec::new();
    for (name, file_name, content) in files {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; \
                 filename=\"{file_name}\"\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={BOUNDARY}"), body)
}

fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[tokio::test]
async fn the_first_user_to_register_is_an_admin_and_the_next_ones_are_not() {
    let app = TestApp::new().await;

    let admin = app.register("alice").await;
    let user = app.register("bob").await;

    let page = app.get("/", Some(&admin)).await;
    assert!(page.body.contains("alice (admin)"), "{}", page.body);
    assert!(page.body.contains("/admin/users"));
    let page = app.get("/", Some(&user)).await;
    assert!(page.body.contains("bob"));
    assert!(!page.body.contains("/admin/users"));
}

#[tokio::test]
async fn registration_refuses_a_taken_username_ignoring_case() {
    let app = TestApp::new().await;
    app.register("alice").await;

    let answer = app
        .post(
            "/register",
            &[("username", "Alice"), ("password", "a long password")],
            None,
        )
        .await;

    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.body.contains("already taken"));
    assert_eq!(answer.session, None);
}

#[tokio::test]
async fn registration_explains_invalid_input() {
    let app = TestApp::new().await;

    let answer = app
        .post(
            "/register",
            &[("username", "a b"), ("password", "short")],
            None,
        )
        .await;

    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        answer
            .body
            .contains("password: must be 10 to 256 characters long")
    );
    // The rejected username is shown back, escaped.
    assert!(answer.body.contains("value=\"a b\""));
}

#[tokio::test]
async fn login_and_logout() {
    let app = TestApp::new().await;
    app.register("alice").await;

    let wrong = app
        .post(
            "/login",
            &[("username", "alice"), ("password", "not the password")],
            None,
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert!(wrong.body.contains("wrong username or password"));
    assert_eq!(wrong.session, None);

    let right = app
        .post(
            "/login",
            &[("username", "ALICE"), ("password", "a long password")],
            None,
        )
        .await;
    assert_eq!(right.status, StatusCode::SEE_OTHER);
    let token = right.session.unwrap();
    assert!(app.get("/", Some(&token)).await.body.contains("alice"));

    let out = app.post("/logout", &[], Some(&token)).await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert!(!app.get("/", Some(&token)).await.body.contains("alice"));
}

#[tokio::test]
async fn sessions_are_stored_as_digests() {
    let app = TestApp::new().await;
    let token = app.register("alice").await;

    let stored: Vec<String> = sqlx::query_scalar("SELECT token_digest FROM sessions")
        .fetch_all(app.db.pool())
        .await
        .unwrap();

    assert_eq!(stored, vec![token_digest(&token)]);
}

#[tokio::test]
async fn the_session_cookie_is_locked_down() {
    let app = TestApp::new().await;

    let answer = app
        .post(
            "/register",
            &[("username", "alice"), ("password", "a long password")],
            None,
        )
        .await;

    let cookie = answer
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/", "Max-Age="] {
        assert!(cookie.contains(attribute), "{cookie} lacks {attribute}");
    }
}

#[tokio::test]
async fn the_users_page_is_for_admins_only() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let user = app.register("bob").await;

    let signed_out = app.get("/admin/users", None).await;
    assert_eq!(signed_out.status, StatusCode::SEE_OTHER);
    assert_eq!(signed_out.location.as_deref(), Some("/login"));

    assert_eq!(
        app.get("/admin/users", Some(&user)).await.status,
        StatusCode::FORBIDDEN
    );
    let bob_id = app.user_id("bob").await;
    let refused = app
        .post(
            &format!("/admin/users/{bob_id}/role"),
            &[("role", "admin")],
            Some(&user),
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let page = app.get("/admin/users", Some(&admin)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("alice") && page.body.contains("bob"));
}

#[tokio::test]
async fn an_admin_promotes_and_demotes_others_but_not_itself() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let user = app.register("bob").await;
    let alice_id = app.user_id("alice").await;
    let bob_id = app.user_id("bob").await;

    let promoted = app
        .post(
            &format!("/admin/users/{bob_id}/role"),
            &[("role", "admin")],
            Some(&admin),
        )
        .await;
    assert_eq!(promoted.status, StatusCode::SEE_OTHER);
    assert_eq!(
        app.get("/admin/users", Some(&user)).await.status,
        StatusCode::OK
    );

    let own = app
        .post(
            &format!("/admin/users/{alice_id}/role"),
            &[("role", "user")],
            Some(&admin),
        )
        .await;
    assert_eq!(own.status, StatusCode::CONFLICT);
    assert!(own.body.contains("your own role"));
}

#[tokio::test]
async fn deleting_a_user_ends_its_sessions() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    let user = app.register("bob").await;
    let bob_id = app.user_id("bob").await;

    let deleted = app
        .post(&format!("/admin/users/{bob_id}/delete"), &[], Some(&admin))
        .await;

    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert!(!app.get("/", Some(&user)).await.body.contains("bob"));
    let page = app.get("/admin/users", Some(&admin)).await;
    assert!(!page.body.contains("bob"));
}

#[tokio::test]
async fn forms_posted_from_another_site_are_refused() {
    let app = TestApp::new().await;
    let admin = app.register("alice").await;
    app.register("bob").await;
    let bob_id = app.user_id("bob").await;

    let answer = app
        .post_from(
            &format!("/admin/users/{bob_id}/delete"),
            &[],
            Some(&admin),
            "https://evil.example",
        )
        .await;

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(
        app.get("/admin/users", Some(&admin))
            .await
            .body
            .contains("bob")
    );
}

#[tokio::test]
async fn pages_carry_security_headers() {
    let app = TestApp::new().await;

    let answer = app.get("/login", None).await;

    assert_eq!(answer.status, StatusCode::OK);
    let csp = answer.headers.get(header::CONTENT_SECURITY_POLICY).unwrap();
    assert!(csp.to_str().unwrap().contains("frame-ancestors 'none'"));
    assert_eq!(
        answer.headers.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
}

#[tokio::test]
async fn unknown_pages_are_404s_and_health_is_ok() {
    let app = TestApp::new().await;

    assert_eq!(app.get("/nope", None).await.status, StatusCode::NOT_FOUND);
    let health = app.get("/healthz", None).await;
    assert_eq!(
        (health.status, health.body.as_str()),
        (StatusCode::OK, "ok")
    );
}
