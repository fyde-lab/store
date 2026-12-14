//! A signed-in user's API tokens: create one (shown once), list and revoke
//! them. A token acts as its user on the write API (`super::api::publish`).

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use super::auth::{Nav, SignedIn};
use super::error::page;
use super::{AppState, WebError};
use crate::domains::api_tokens::{
    API_TOKEN_PREFIX, ApiTokensError, CreateApiToken, MAX_API_TOKEN_NAME_LEN,
};
use crate::domains::users::User;
use crate::tools::time::date;

struct TokenRow {
    id: Uuid,
    name: String,
    /// `YYYY-MM-DD`, UTC.
    created_at: String,
    /// `YYYY-MM-DD`, UTC, or "never".
    last_used_at: String,
}

/// A token just created: the only time its value is shown.
struct CreatedToken {
    name: String,
    token: String,
}

#[derive(Template)]
#[template(path = "api_tokens.html")]
struct TokensPage {
    nav: Nav,
    tokens: Vec<TokenRow>,
    created: Option<CreatedToken>,
    error: Option<String>,
    publish_url: String,
    prefix: &'static str,
    max_name_len: u64,
}

impl From<ApiTokensError> for WebError {
    fn from(err: ApiTokensError) -> Self {
        match err {
            ApiTokensError::NotFound => WebError::NotFound,
            ApiTokensError::Storage(err) => WebError::Internal(err),
            err @ (ApiTokensError::InvalidInput(_) | ApiTokensError::LimitReached(_)) => {
                WebError::Conflict(err.to_string())
            }
        }
    }
}

async fn render(
    state: &AppState,
    user: &User,
    status: StatusCode,
    created: Option<CreatedToken>,
    error: Option<String>,
) -> Result<Response, WebError> {
    let tokens = state
        .api_tokens
        .list(user.id)
        .await?
        .into_iter()
        .map(|token| TokenRow {
            id: token.id,
            created_at: date(token.created_at),
            last_used_at: token
                .last_used_at
                .map(date)
                .unwrap_or_else(|| "never".to_string()),
            name: token.name,
        })
        .collect();
    let shows_secret = created.is_some();
    let mut response = page(
        status,
        &TokensPage {
            nav: Nav::of(Some(user)),
            tokens,
            created,
            error,
            publish_url: format!("{}/api/v1/publish", state.config.public_origin),
            prefix: API_TOKEN_PREFIX,
            max_name_len: MAX_API_TOKEN_NAME_LEN,
        },
    )?;
    if shows_secret {
        // Never kept by the browser nor anything between it and the store.
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    Ok(response)
}

pub async fn list(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
) -> Result<Response, WebError> {
    render(&state, &user, StatusCode::OK, None, None).await
}

#[derive(Deserialize)]
pub struct CreateForm {
    name: String,
}

pub async fn create(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    Form(form): Form<CreateForm>,
) -> Result<Response, WebError> {
    let created = state
        .api_tokens
        .create(CreateApiToken {
            user_id: user.id,
            name: form.name,
        })
        .await;
    match created {
        Ok(created) => {
            let created = CreatedToken {
                name: created.api_token.name,
                token: created.token,
            };
            render(&state, &user, StatusCode::OK, Some(created), None).await
        }
        Err(err @ (ApiTokensError::InvalidInput(_) | ApiTokensError::LimitReached(_))) => {
            render(
                &state,
                &user,
                StatusCode::UNPROCESSABLE_ENTITY,
                None,
                Some(err.to_string()),
            )
            .await
        }
        Err(err) => Err(err.into()),
    }
}

pub async fn revoke(
    State(state): State<AppState>,
    SignedIn(user): SignedIn,
    Path(token_id): Path<Uuid>,
) -> Result<Response, WebError> {
    state.api_tokens.revoke(user.id, token_id).await?;
    Ok(Redirect::to("/my/tokens").into_response())
}
