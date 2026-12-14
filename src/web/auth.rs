//! Who is calling: the session cookie, resolved once per request by these
//! extractors. A page taking [`SignedIn`] or [`Admin`] can't be reached by
//! anyone else, so handlers never check roles themselves. The role is read
//! again on every request, so a demotion takes effect at once.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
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

/// The user an API token (`Authorization: Bearer <token>`) acts as, for
/// the write API. A request without a valid token gets a 401 JSON error;
/// the session cookie is never looked at.
pub struct ApiUser(pub User);

impl FromRequestParts<AppState> for ApiUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let unauthorized = || {
            super::api::error(
                StatusCode::UNAUTHORIZED,
                "a valid API token is required (Authorization: Bearer <token>)",
            )
        };
        let Some(token) = bearer_token(&parts.headers) else {
            return Err(unauthorized());
        };
        let api_token = state
            .api_tokens
            .authenticate(token)
            .await
            .map_err(super::api::internal)?
            .ok_or_else(unauthorized)?;
        let user = state
            .users
            .fetch(api_token.user_id)
            .await
            .map_err(super::api::internal)?
            .ok_or_else(unauthorized)?;
        logging::record_user_id(user.id);
        Ok(ApiUser(user))
    }
}

/// The token of an `Authorization: Bearer <token>` header, whatever the
/// scheme's case.
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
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

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(authorization: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static(authorization),
        );
        headers
    }

    #[test]
    fn reads_a_bearer_token_whatever_the_schemes_case() {
        assert_eq!(bearer_token(&headers("Bearer fst_abc")), Some("fst_abc"));
        assert_eq!(bearer_token(&headers("bearer  fst_abc ")), Some("fst_abc"));
    }

    #[test]
    fn rejects_anything_but_a_bearer_token() {
        assert_eq!(bearer_token(&HeaderMap::new()), None);
        assert_eq!(bearer_token(&headers("Basic abc")), None);
        assert_eq!(bearer_token(&headers("Bearer ")), None);
        assert_eq!(bearer_token(&headers("fst_abc")), None);
    }
}
