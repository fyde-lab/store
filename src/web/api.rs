//! The JSON API. Its reads are what fyde clients (fyde-sdk) read scripts
//! from: unauthenticated, they only ever show approved versions, which the
//! public pages show too. Each script carries `url`, where that exact version
//! stays served ([`fetch_version`]), which installations record. Its one
//! write, [`publish`], is what fyde-scripts' `publish` calls, with an API
//! token ([`super::auth::ApiUser`]).

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use uuid::Uuid;

use super::AppState;
use super::auth::ApiUser;
use super::scripts::read_upload;
use crate::domains::scripts::{
    Actor, LiveScript, Publish, ScriptParameter, ScriptsError, manifest, storage_live,
};
use crate::tools::time::to_unix_secs;

#[derive(Debug, Serialize)]
pub struct ApiScript {
    pub id: Uuid,
    pub name: String,
    /// The approved version served.
    pub version: u64,
    /// Unix seconds when that version was approved.
    pub last_updated: i64,
    pub description: String,
    pub short_description: String,
    pub allowed_domains: Vec<String>,
    #[serde(rename = "type")]
    pub script_type: String,
    pub parameters: BTreeMap<String, ScriptParameter>,
    pub icon_id: Option<Uuid>,
    pub uses_browser: bool,
    /// Where this exact version is served, with its source, for as long as
    /// the script exists ([`fetch_version`]).
    pub url: String,
    /// The Lua source: only when fetching one script.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ApiScript {
    fn of(live: LiveScript, with_source: bool, public_origin: &str) -> Self {
        let content = live.content;
        Self {
            url: version_url(public_origin, live.script_id, live.version),
            id: live.script_id,
            name: content.name,
            version: live.version,
            last_updated: to_unix_secs(live.last_updated),
            description: content.description,
            short_description: content.short_description,
            allowed_domains: content.allowed_domains,
            script_type: content.script_type,
            parameters: content.parameters,
            icon_id: content.icon_id,
            uses_browser: content.uses_browser,
            source: with_source.then_some(content.source),
        }
    }
}

/// Where `script_id`'s `version` is served by [`fetch_version`].
pub fn version_url(public_origin: &str, script_id: Uuid, version: u64) -> String {
    format!("{public_origin}/api/v1/scripts/{script_id}/versions/{version}")
}

#[derive(Debug, Serialize)]
pub struct ScriptsList {
    /// Most recently approved first.
    pub scripts: Vec<ApiScript>,
}

#[derive(Debug, Serialize)]
struct ApiError {
    error: String,
}

pub(super) fn error(status: StatusCode, error: impl Into<String>) -> Response {
    (
        status,
        Json(ApiError {
            error: error.into(),
        }),
    )
        .into_response()
}

pub(super) fn internal(err: impl std::fmt::Display) -> Response {
    tracing::error!(error = %err, "api request failed");
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

/// Every script with an approved version, at that version, without its
/// source.
pub async fn list(State(state): State<AppState>) -> Response {
    match state.scripts.list_live().await {
        Ok(scripts) => Json(ScriptsList {
            scripts: scripts
                .into_iter()
                .map(|live| ApiScript::of(live, false, &state.config.public_origin))
                .collect(),
        })
        .into_response(),
        Err(err) => internal(err),
    }
}

/// One script at its approved version, with its source. 404 if it has none.
pub async fn fetch(State(state): State<AppState>, Path(script_id): Path<Uuid>) -> Response {
    match state.scripts.fetch_live(script_id).await {
        Ok(Some(live)) => {
            Json(ApiScript::of(live, true, &state.config.public_origin)).into_response()
        }
        Ok(None) => error(StatusCode::NOT_FOUND, "no approved script with this id"),
        Err(err) => internal(err),
    }
}

/// One approved version of a script, with its source: what a fyde
/// installation records ([`ApiScript::url`]) and runs. An approved version
/// never changes, so it's cached as immutable. 404 for a version that isn't
/// approved (pending, rejected, superseded) or doesn't exist.
pub async fn fetch_version(
    State(state): State<AppState>,
    Path((script_id, version)): Path<(Uuid, u64)>,
) -> Response {
    match state.scripts.fetch_version(None, script_id, version).await {
        Ok(details) => {
            let mut response = Json(ApiScript::of(
                storage_live(details.version),
                true,
                &state.config.public_origin,
            ))
            .into_response();
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            response
        }
        Err(ScriptsError::NotFound) => error(
            StatusCode::NOT_FOUND,
            "no approved version with this number",
        ),
        Err(err) => internal(err),
    }
}

#[derive(Debug, Serialize)]
pub struct PublishResponse {
    pub id: Uuid,
    /// The script's latest version: the one just added, or the unchanged
    /// latest.
    pub version: u64,
    /// That version's review status: `pending` until an admin approves it.
    pub status: &'static str,
    /// Whether a version was added.
    pub changed: bool,
    /// The script's page.
    pub url: String,
}

/// Publishes a fyde-scripts folder as the token's user: the same multipart
/// fields as the upload form (`manifest`, `script`, optional `icon` and
/// `type`), added as a new version of the user's own script with that name,
/// or as a new script, pending review either way. Publishing what the
/// script's latest version already holds adds nothing (`changed: false`).
pub async fn publish(
    State(state): State<AppState>,
    ApiUser(user): ApiUser,
    multipart: Multipart,
) -> Response {
    let files = match read_upload(multipart).await {
        Ok(files) => files,
        Err(message) => return error(StatusCode::UNPROCESSABLE_ENTITY, message),
    };
    let content = match manifest::parse(&files.manifest, files.source, &files.script_type) {
        Ok(content) => content,
        Err(message) => return error(StatusCode::UNPROCESSABLE_ENTITY, message),
    };
    let published = state
        .scripts
        .publish(Publish {
            actor: Actor {
                id: user.id,
                is_admin: user.is_admin(),
            },
            content,
            icon: files.icon,
        })
        .await;
    match published {
        Ok(published) => Json(PublishResponse {
            id: published.script_id,
            version: published.version,
            status: published.status.as_str(),
            changed: published.changed,
            url: format!(
                "{}/scripts/{}",
                state.config.public_origin, published.script_id
            ),
        })
        .into_response(),
        Err(ScriptsError::InvalidInput(message)) => {
            error(StatusCode::UNPROCESSABLE_ENTITY, message)
        }
        Err(err) => internal(err),
    }
}
