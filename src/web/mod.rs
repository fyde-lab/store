//! The web UI: HTML pages rendered on the server (`templates/`), forms
//! posted back to it, and a session cookie. A transport adapter like the
//! server's `grpc_handler.rs` files: it translates forms to domain inputs
//! and domain results to pages, with every business rule left to the
//! domains' services. Who may call what is decided once, by the extractors
//! in [`auth`].

mod accounts;
mod admin_users;
mod api;
mod api_tokens;
pub mod auth;
mod error;
mod reviews;
mod scripts;
mod security;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::domains::api_tokens::ApiTokensService;
use crate::domains::icons::IconsService;
use crate::domains::scripts::ScriptsService;
use crate::domains::sessions::SessionsService;
use crate::domains::users::UsersService;
use crate::tools::logging;

pub use error::WebError;

/// How the store is reached from browsers.
#[derive(Debug, Clone)]
pub struct WebConfig {
    /// The origin pages are served from (`https://store.example.com`),
    /// which every form must be posted from (see [`security`]).
    pub public_origin: String,
    /// Whether the session cookie is only sent over HTTPS: on whenever
    /// [`Self::public_origin`] is `https`.
    pub secure_cookies: bool,
}

impl WebConfig {
    /// Reads the origin from the store's public URL (`FYDE_STORE_PUBLIC_URL`),
    /// which must be `http` or `https`.
    pub fn from_public_url(public_url: &str) -> Result<Self, String> {
        let url = url::Url::parse(public_url)
            .map_err(|err| format!("invalid public URL {public_url:?}: {err}"))?;
        let secure_cookies = match url.scheme() {
            "https" => true,
            "http" => false,
            scheme => return Err(format!("invalid public URL scheme {scheme:?}")),
        };
        Ok(Self {
            public_origin: url.origin().ascii_serialization(),
            secure_cookies,
        })
    }
}

#[derive(Clone)]
pub struct AppState {
    pub users: Arc<dyn UsersService>,
    pub sessions: Arc<dyn SessionsService>,
    pub api_tokens: Arc<dyn ApiTokensService>,
    pub scripts: Arc<dyn ScriptsService>,
    pub icons: Arc<dyn IconsService>,
    pub config: Arc<WebConfig>,
}

/// An upload's script (1 MiB) and icon (1 MiB) at most, plus its manifest
/// and the form's overhead.
const MAX_UPLOAD_SIZE: usize = 3 * 1024 * 1024;

/// Every page under this long to produce, or a 408.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Content Security Policy: everything from the store itself, no inline
/// scripts, and no framing (clickjacking).
const CONTENT_SECURITY_POLICY: &str =
    "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'";

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(scripts::list))
        .route("/healthz", get(|| async { "ok" }))
        .route("/static/style.css", get(stylesheet))
        .route(
            "/register",
            get(accounts::register_form).post(accounts::register),
        )
        .route("/login", get(accounts::login_form).post(accounts::login))
        .route("/logout", post(accounts::logout))
        .route("/my/scripts", get(scripts::list_mine))
        .route("/my/tokens", get(api_tokens::list).post(api_tokens::create))
        .route("/my/tokens/{id}/revoke", post(api_tokens::revoke))
        .route("/scripts/new", get(scripts::new_form))
        .route(
            "/scripts",
            post(scripts::upload).layer(DefaultBodyLimit::max(MAX_UPLOAD_SIZE)),
        )
        .route("/scripts/{id}", get(scripts::show))
        .route("/scripts/{id}/delete", post(scripts::delete))
        .route("/scripts/{id}/versions/new", get(scripts::new_version_form))
        .route(
            "/scripts/{id}/versions",
            post(scripts::upload_version).layer(DefaultBodyLimit::max(MAX_UPLOAD_SIZE)),
        )
        .route(
            "/scripts/{id}/versions/{version}",
            get(scripts::show_version),
        )
        .route(
            "/scripts/{id}/versions/{version}/review",
            post(reviews::review),
        )
        .route("/icons/{id}", get(scripts::icon))
        .route("/admin/reviews", get(reviews::list))
        .route("/api/v1/scripts", get(api::list))
        .route(
            "/api/v1/publish",
            post(api::publish).layer(DefaultBodyLimit::max(MAX_UPLOAD_SIZE)),
        )
        .route("/api/v1/scripts/{id}", get(api::fetch))
        .route(
            "/api/v1/scripts/{id}/versions/{version}",
            get(api::fetch_version),
        )
        .route("/api/v1/icons/{id}", get(scripts::icon))
        .route("/admin/users", get(admin_users::list))
        .route("/admin/users/{id}/role", post(admin_users::set_role))
        .route("/admin/users/{id}/delete", post(admin_users::delete))
        .fallback(|| async { WebError::NotFound })
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            security::check_origin,
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(logging::make_span)
                .on_request(())
                .on_response(logging::on_response),
        )
        .with_state(state)
}

async fn stylesheet() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../static/style.css"),
    )
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn reads_the_origin_and_cookie_security_from_the_public_url() {
        let config = WebConfig::from_public_url("https://store.example.com/some/path").unwrap();
        assert_eq!(config.public_origin, "https://store.example.com");
        assert!(config.secure_cookies);

        let config = WebConfig::from_public_url("http://localhost:40060").unwrap();
        assert_eq!(config.public_origin, "http://localhost:40060");
        assert!(!config.secure_cookies);
    }

    #[test]
    fn refuses_other_schemes_and_garbage() {
        assert!(WebConfig::from_public_url("ftp://store.example.com").is_err());
        assert!(WebConfig::from_public_url("not a url").is_err());
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod scripts_tests;

#[cfg(test)]
mod api_tests;

#[cfg(test)]
mod publish_tests;
