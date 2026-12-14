//! Who is calling: the session cookie, resolved once per request by these
//! extractors. A page taking [`SignedIn`] or [`Admin`] can't be reached by
//! anyone else, so handlers never check roles themselves. The role is read
//! again on every request, so a demotion takes effect at once.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};

use super::{AppState, WebConfig, WebError};
use crate::domains::sessions::SESSION_TTL;
use crate::domains::users::User;
use crate::tools::logging;

pub const SESSION_COOKIE: &str = "fyde_store_session";

/// The cookie holding a new session's `token`. `HttpOnly` (no script reads
/// it), `SameSite=Lax` (other sites' forms post without it), `Secure` behind
/// HTTPS, and expiring with the session.
pub fn session_cookie(token: String, config: &WebConfig) -> Cookie<'static> {
    let max_age = i64::try_from(SESSION_TTL.as_secs()).unwrap_or(i64::MAX);
    Cookie::build((SESSION_COOKIE, token))
        .http_only(true)
        .secure(config.secure_cookies)
        .same_site(SameSite::Lax)
        .path("/")
        .max_age(cookie::time::Duration::seconds(max_age))
        .build()
}

/// A cookie that makes the browser forget the session's.
pub fn session_cookie_removal() -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE, "")).path("/").build()
}

/// The signed-in user, if any.
pub struct CurrentUser(pub Option<User>);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = WebError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let Some(token) = jar
            .get(SESSION_COOKIE)
            .map(|cookie| cookie.value().to_string())
        else {
            return Ok(CurrentUser(None));
        };
        let Some(session) = state.sessions.authenticate(&token).await? else {
            return Ok(CurrentUser(None));
        };
        let user = state.users.fetch(session.user_id).await?;
        if let Some(user) = &user {
            logging::record_user_id(user.id);
        }
        Ok(CurrentUser(user))
    }
}

/// A signed-in user: anyone else is sent to the login page.
pub struct SignedIn(pub User);

impl FromRequestParts<AppState> for SignedIn {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match CurrentUser::from_request_parts(parts, state).await {
            Ok(CurrentUser(Some(user))) => Ok(SignedIn(user)),
            Ok(CurrentUser(None)) => Err(Redirect::to("/login").into_response()),
            Err(err) => Err(err.into_response()),
        }
    }
}

/// A signed-in admin: anyone signed out is sent to the login page, a
/// signed-in non-admin gets a 403.
pub struct Admin(pub User);

impl FromRequestParts<AppState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let SignedIn(user) = SignedIn::from_request_parts(parts, state).await?;
        if user.is_admin() {
            Ok(Admin(user))
        } else {
            Err(WebError::Forbidden("This page is for admins only.".to_string()).into_response())
        }
    }
}

/// What the navigation bar of every page shows about the caller.
#[derive(Debug, Default, Clone)]
pub struct Nav {
    pub user: Option<NavUser>,
}

#[derive(Debug, Clone)]
pub struct NavUser {
    pub username: String,
    pub is_admin: bool,
}

impl Nav {
    pub fn of(user: Option<&User>) -> Self {
        Self {
            user: user.map(|user| NavUser {
                username: user.username.clone(),
                is_admin: user.is_admin(),
            }),
        }
    }
}
