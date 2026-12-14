//! Admins manage users: promote, demote, delete.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use uuid::Uuid;

use super::auth::{Admin, Nav};
use super::error::page;
use super::{AppState, WebError};
use crate::domains::users::{DeleteUser, Role, SetRole};
use crate::tools::time::date;

struct UserRow {
    id: Uuid,
    username: String,
    role: &'static str,
    is_admin: bool,
    is_self: bool,
    /// `YYYY-MM-DD`, UTC.
    created_at: String,
}

#[derive(Template)]
#[template(path = "admin_users.html")]
struct UsersPage {
    nav: Nav,
    users: Vec<UserRow>,
}

pub async fn list(
    State(state): State<AppState>,
    Admin(admin): Admin,
) -> Result<Response, WebError> {
    let users = state
        .users
        .list()
        .await?
        .into_iter()
        .map(|user| UserRow {
            id: user.id,
            role: user.role.as_str(),
            is_admin: user.is_admin(),
            is_self: user.id == admin.id,
            created_at: date(user.created_at),
            username: user.username,
        })
        .collect();
    page(
        StatusCode::OK,
        &UsersPage {
            nav: Nav::of(Some(&admin)),
            users,
        },
    )
}

#[derive(Deserialize)]
pub struct RoleForm {
    role: String,
}

pub async fn set_role(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(user_id): Path<Uuid>,
    Form(form): Form<RoleForm>,
) -> Result<Response, WebError> {
    let role = Role::parse(&form.role)
        .ok_or_else(|| WebError::Conflict(format!("unknown role {:?}", form.role)))?;
    state
        .users
        .set_role(SetRole {
            actor_id: admin.id,
            user_id,
            role,
        })
        .await?;
    Ok(Redirect::to("/admin/users").into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    Admin(admin): Admin,
    Path(user_id): Path<Uuid>,
) -> Result<Response, WebError> {
    state
        .users
        .delete(DeleteUser {
            actor_id: admin.id,
            user_id,
        })
        .await?;
    Ok(Redirect::to("/admin/users").into_response())
}
