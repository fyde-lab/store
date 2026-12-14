//! Admins review uploads.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use super::auth::{Admin, Nav};
use super::error::page;
use super::scripts::{actor, version_page};
use super::{AppState, WebError};
use crate::domains::scripts::{Decision, ReviewVersion, ScriptsError};
use crate::tools::time::date;

struct PendingRow {
    script_id: Uuid,
    version: u64,
    name: String,
    owner: String,
    uploaded_at: String,
    is_update: bool,
}

#[derive(Template)]
#[template(path = "admin_reviews.html")]
struct ReviewsPage {
    nav: Nav,
    pending: Vec<PendingRow>,
}

pub async fn list(
    State(state): State<AppState>,
    Admin(admin): Admin,
) -> Result<Response, WebError> {
    let pending = state
        .scripts
        .list_pending()
        .await?
        .into_iter()
        .map(|version| PendingRow {
            script_id: version.script_id,
            version: version.version,
            name: version.name,
            owner: version.owner_username,
            uploaded_at: date(version.uploaded_at),
            is_update: version.is_update,
        })
        .collect();
    page(
        StatusCode::OK,
        &ReviewsPage {
            nav: Nav::of(Some(&admin)),
            pending,
        },
    )
}

#[derive(Deserialize)]
pub struct ReviewForm {
    decision: String,
    #[serde(default)]
    note: String,
}

pub async fn review(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path((script_id, version)): Path<(Uuid, u64)>,
    Form(form): Form<ReviewForm>,
) -> Result<Response, WebError> {
    let decision = match form.decision.as_str() {
        "approve" => Decision::Approve,
        "reject" => Decision::Reject,
        other => return Err(WebError::Conflict(format!("unknown decision {other:?}"))),
    };
    let reviewed = state
        .scripts
        .review(ReviewVersion {
            actor: actor(&admin),
            script_id,
            version,
            decision,
            note: form.note,
        })
        .await;
    match reviewed {
        Ok(()) => Ok(Redirect::to("/admin/reviews").into_response()),
        Err(ScriptsError::InvalidInput(error)) => {
            let version =
                version_page(&state, Some(&admin), script_id, version, Some(error)).await?;
            page(StatusCode::UNPROCESSABLE_ENTITY, &version)
        }
        Err(err) => Err(err.into()),
    }
}
