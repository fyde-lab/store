//! The JSON API fyde-server reads scripts from. Unauthenticated: it only
//! ever shows approved versions, which the public pages show too. Shapes
//! mirror `scripts.v1.Script` / `ScriptMetadata`, so the server only
//! translates field by field.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use uuid::Uuid;

use super::AppState;
use crate::domains::scripts::{LiveScript, ScriptParameter};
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
    /// The Lua source: only when fetching one script.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ApiScript {
    fn of(live: LiveScript, with_source: bool) -> Self {
        let content = live.content;
        Self {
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

#[derive(Debug, Serialize)]
pub struct ScriptsList {
    /// Most recently approved first.
    pub scripts: Vec<ApiScript>,
}

#[derive(Debug, Serialize)]
struct ApiError {
    error: &'static str,
}

fn error(status: StatusCode, error: &'static str) -> Response {
    (status, Json(ApiError { error })).into_response()
}

fn internal(err: impl std::fmt::Display) -> Response {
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
                .map(|live| ApiScript::of(live, false))
                .collect(),
        })
        .into_response(),
        Err(err) => internal(err),
    }
}

/// One script at its approved version, with its source. 404 if it has none.
pub async fn fetch(State(state): State<AppState>, Path(script_id): Path<Uuid>) -> Response {
    match state.scripts.fetch_live(script_id).await {
        Ok(Some(live)) => Json(ApiScript::of(live, true)).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "no approved script with this id"),
        Err(err) => internal(err),
    }
}
