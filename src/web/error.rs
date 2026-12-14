use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use super::auth::Nav;
use crate::domains::icons::IconsError;
use crate::domains::scripts::ScriptsError;
use crate::domains::sessions::SessionsError;
use crate::domains::users::UsersError;

/// What a page answers when it can't do what was asked, as an error page.
/// Server faults are logged with their details and shown generically.
#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("not found")]
    NotFound,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("internal: {0}")]
    Internal(String),
}

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage<'a> {
    nav: Nav,
    title: &'a str,
    message: &'a str,
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        let (status, title, message) = match &self {
            WebError::NotFound => (
                StatusCode::NOT_FOUND,
                "Not found",
                "There's nothing here.".to_string(),
            ),
            WebError::Forbidden(message) => (StatusCode::FORBIDDEN, "Forbidden", message.clone()),
            WebError::Conflict(message) => (StatusCode::CONFLICT, "Not possible", message.clone()),
            WebError::Internal(err) => {
                tracing::error!(error = %err, "request failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Something went wrong",
                    "The store couldn't do this. Please try again later.".to_string(),
                )
            }
        };
        // The signed-in user isn't known here: the error page shows the
        // signed-out navigation.
        let page = ErrorPage {
            nav: Nav::default(),
            title,
            message: &message,
        };
        match page.render() {
            Ok(body) => (status, Html(body)).into_response(),
            Err(err) => {
                tracing::error!(error = %err, "failed to render the error page");
                status.into_response()
            }
        }
    }
}

impl From<askama::Error> for WebError {
    fn from(err: askama::Error) -> Self {
        WebError::Internal(format!("failed to render a page: {err}"))
    }
}

impl From<SessionsError> for WebError {
    fn from(err: SessionsError) -> Self {
        WebError::Internal(err.to_string())
    }
}

impl From<UsersError> for WebError {
    fn from(err: UsersError) -> Self {
        match err {
            UsersError::NotFound => WebError::NotFound,
            UsersError::NotAllowed(message) => WebError::Conflict(message),
            err @ (UsersError::InvalidInput(_)
            | UsersError::UsernameTaken
            | UsersError::InvalidCredentials) => WebError::Conflict(err.to_string()),
            UsersError::Storage(err) => WebError::Internal(err),
        }
    }
}

impl From<ScriptsError> for WebError {
    fn from(err: ScriptsError) -> Self {
        match err {
            ScriptsError::NotFound => WebError::NotFound,
            ScriptsError::NotAllowed(message) => WebError::Forbidden(message),
            err @ ScriptsError::InvalidInput(_) => WebError::Conflict(err.to_string()),
            ScriptsError::Storage(err) => WebError::Internal(err),
        }
    }
}

impl From<IconsError> for WebError {
    fn from(err: IconsError) -> Self {
        match err {
            err @ IconsError::InvalidInput(_) => WebError::Conflict(err.to_string()),
            IconsError::Storage(err) => WebError::Internal(err),
        }
    }
}

/// Renders `template` as a page with `status`.
pub fn page(status: StatusCode, template: &impl Template) -> Result<Response, WebError> {
    Ok((status, Html(template.render()?)).into_response())
}
