//! Cross-site request forgery protection. The session cookie is
//! `SameSite=Lax`, so other sites' forms already post without it; on top of
//! that, a state-changing request whose browser says it comes from another
//! origin is refused outright.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::{AppState, WebError};

pub async fn check_origin(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if is_safe(request.method()) || is_same_origin(request.headers(), &state.config.public_origin) {
        next.run(request).await
    } else {
        WebError::Forbidden("This form was sent from another site.".to_string()).into_response()
    }
}

fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// Browsers send `Origin` with every form post, and `Sec-Fetch-Site` with
/// every request: either one naming another site is refused. A request
/// with neither isn't from a browser, so it carries no ambient cookie.
fn is_same_origin(headers: &HeaderMap, public_origin: &str) -> bool {
    if let Some(origin) = headers.get("origin") {
        return origin.as_bytes() == public_origin.as_bytes();
    }
    match headers.get("sec-fetch-site") {
        Some(site) => matches!(site.as_bytes(), b"same-origin" | b"none"),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    const ORIGIN: &str = "https://store.example.com";

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(*name, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn the_stores_own_origin_passes() {
        assert!(is_same_origin(&headers(&[("origin", ORIGIN)]), ORIGIN));
    }

    #[test]
    fn another_origin_is_refused_whatever_sec_fetch_site_says() {
        assert!(!is_same_origin(
            &headers(&[
                ("origin", "https://evil.example"),
                ("sec-fetch-site", "same-origin")
            ]),
            ORIGIN
        ));
        assert!(!is_same_origin(&headers(&[("origin", "null")]), ORIGIN));
    }

    #[test]
    fn without_origin_sec_fetch_site_decides() {
        assert!(is_same_origin(
            &headers(&[("sec-fetch-site", "same-origin")]),
            ORIGIN
        ));
        assert!(!is_same_origin(
            &headers(&[("sec-fetch-site", "cross-site")]),
            ORIGIN
        ));
        assert!(!is_same_origin(
            &headers(&[("sec-fetch-site", "same-site")]),
            ORIGIN
        ));
    }

    #[test]
    fn a_request_without_either_is_not_from_a_browser() {
        assert!(is_same_origin(&HeaderMap::new(), ORIGIN));
    }

    #[test]
    fn reads_are_always_safe() {
        assert!(is_safe(&Method::GET));
        assert!(!is_safe(&Method::POST));
    }
}
