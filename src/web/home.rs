use askama::Template;
use axum::http::StatusCode;
use axum::response::Response;

use super::WebError;
use super::auth::{CurrentUser, Nav};
use super::error::page;

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage {
    nav: Nav,
}

pub async fn show(CurrentUser(user): CurrentUser) -> Result<Response, WebError> {
    page(
        StatusCode::OK,
        &HomePage {
            nav: Nav::of(user.as_ref()),
        },
    )
}
