//! Registration, login and logout.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;

use super::auth::{CurrentUser, Nav, SESSION_COOKIE, session_cookie, session_cookie_removal};
use super::error::page;
use super::{AppState, WebError};
use crate::domains::users::{
    Login, MAX_PASSWORD_CHARS, MAX_USERNAME_CHARS, MIN_PASSWORD_CHARS, MIN_USERNAME_CHARS,
    Register, UsersError,
};

#[derive(Template)]
#[template(path = "register.html")]
struct RegisterPage {
    nav: Nav,
    username: String,
    error: Option<String>,
    min_username: u64,
    max_username: u64,
    min_password: u64,
    max_password: u64,
}

impl RegisterPage {
    fn new(nav: Nav, username: String, error: Option<String>) -> Self {
        Self {
            nav,
            username,
            error,
            min_username: MIN_USERNAME_CHARS,
            max_username: MAX_USERNAME_CHARS,
            min_password: MIN_PASSWORD_CHARS,
            max_password: MAX_PASSWORD_CHARS,
        }
    }
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    nav: Nav,
    username: String,
    error: Option<String>,
}

#[derive(Deserialize)]
pub struct CredentialsForm {
    username: String,
    password: String,
}

pub async fn register_form(CurrentUser(user): CurrentUser) -> Result<Response, WebError> {
    page(
        StatusCode::OK,
        &RegisterPage::new(Nav::of(user.as_ref()), String::new(), None),
    )
}

pub async fn register(
    State(state): State<AppState>,
    jar: CookieJar,
    Form(form): Form<CredentialsForm>,
) -> Result<Response, WebError> {
    let registered = state
        .users
        .register(Register {
            username: form.username.clone(),
            password: form.password,
        })
        .await;
    let user = match registered {
        Ok(user) => user,
        Err(err @ (UsersError::InvalidInput(_) | UsersError::UsernameTaken)) => {
            return page(
                StatusCode::UNPROCESSABLE_ENTITY,
                &RegisterPage::new(Nav::default(), form.username, Some(err.to_string())),
            );
        }
        Err(err) => return Err(err.into()),
    };
    let session = state.sessions.create(user.id).await?;
    let jar = jar.add(session_cookie(session.token, &state.config));
    Ok((jar, Redirect::to("/")).into_response())
}

pub async fn login_form(CurrentUser(user): CurrentUser) -> Result<Response, WebError> {
    page(
        StatusCode::OK,
        &LoginPage {
            nav: Nav::of(user.as_ref()),
            username: String::new(),
            error: None,
        },
    )
}

pub async fn login(
    State(state): State<AppState>,
    jar: CookieJar,
    Form(form): Form<CredentialsForm>,
) -> Result<Response, WebError> {
    let authenticated = state
        .users
        .authenticate(Login {
            username: form.username.clone(),
            password: form.password,
        })
        .await;
    let user = match authenticated {
        Ok(user) => user,
        Err(err @ UsersError::InvalidCredentials) => {
            return page(
                StatusCode::UNAUTHORIZED,
                &LoginPage {
                    nav: Nav::default(),
                    username: form.username,
                    error: Some(err.to_string()),
                },
            );
        }
        Err(err) => return Err(err.into()),
    };
    // A session already open in this browser is replaced, not left behind.
    if let Some(previous) = jar.get(SESSION_COOKIE) {
        state.sessions.revoke(previous.value()).await?;
    }
    let session = state.sessions.create(user.id).await?;
    let jar = jar.add(session_cookie(session.token, &state.config));
    Ok((jar, Redirect::to("/")).into_response())
}

pub async fn logout(State(state): State<AppState>, jar: CookieJar) -> Result<Response, WebError> {
    if let Some(cookie) = jar.get(SESSION_COOKIE) {
        state.sessions.revoke(cookie.value()).await?;
    }
    let jar = jar.remove(session_cookie_removal());
    Ok((jar, Redirect::to("/")).into_response())
}
