//! Process-wide logging: the `tracing` subscriber `main.rs` installs once at
//! startup ([`init`]), and the per-request callbacks `serve` hands to
//! `tower_http`'s `TraceLayer`, so every HTTP request is logged exactly once,
//! when it finishes, at a level matching its status, except the health
//! check ([`UNLOGGED_PATH`]), which isn't logged at all.

use std::env::VarError;
use std::io::IsTerminal;
use std::time::Duration;

use axum::http::{Request, Response, StatusCode};
use tracing::Span;
use tracing::field::{Empty, display};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use uuid::Uuid;

/// Selects the output format: `text` (the default, human-readable, colored
/// only when stdout is a terminal) or `json` (one object per line, for log
/// collectors).
const FORMAT_ENV: &str = "LOG_FORMAT";

/// The health check, polled by load balancers and orchestrators often
/// enough to drown every other line.
const UNLOGGED_PATH: &str = "/healthz";

/// Installs the global `tracing` subscriber, writing to stdout. Verbosity
/// comes from `RUST_LOG` (standard `EnvFilter` directives, defaulting to
/// `info`), the format from [`FORMAT_ENV`]. An invalid value in either fails
/// startup rather than silently logging less than was asked for.
pub fn init() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env()
        .map_err(|err| format!("failed to parse {}: {err}", EnvFilter::DEFAULT_ENV))?;

    let format = match std::env::var(FORMAT_ENV) {
        Ok(format) => format,
        Err(VarError::NotPresent) => String::new(),
        Err(err) => return Err(format!("failed to read {FORMAT_ENV}: {err}").into()),
    };

    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let installed = match format.as_str() {
        "" | "text" => builder.with_ansi(use_colors()).try_init(),
        "json" => builder
            .json()
            .flatten_event(true)
            .with_span_list(false)
            .try_init(),
        other => {
            return Err(
                format!("invalid {FORMAT_ENV} {other:?}: expected \"text\" or \"json\"").into(),
            );
        }
    };

    installed.map_err(|err| format!("failed to install the logging subscriber: {err}").into())
}

/// Colors only on an interactive terminal (so `docker logs` and files never
/// get escape codes), and never when `NO_COLOR` is set (<https://no-color.org>).
fn use_colors() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// Opens the span every log line emitted while serving one request is
/// nested under.
///
/// Never records headers nor the query string: the `cookie` header carries
/// the session token. `user_id` is filled in by `web::auth` once the session
/// is resolved, `latency_ms` and `status` by [`on_response`].
///
/// Returns [`Span::none`] for [`UNLOGGED_PATH`], which every other callback
/// here takes as a cue to log nothing.
pub fn make_span<B>(request: &Request<B>) -> Span {
    if request.uri().path() == UNLOGGED_PATH {
        return Span::none();
    }

    tracing::info_span!(
        "request",
        id = %Uuid::new_v4(),
        method = %request.method(),
        path = %request.uri().path(),
        user_id = Empty,
    )
}

/// Logs the finished request, at a level matching its status.
pub fn on_response<B>(response: &Response<B>, latency: Duration, span: &Span) {
    if span.is_none() {
        return;
    }

    let status = response.status();
    let latency_ms = millis(latency);
    match severity(status) {
        Severity::Info => tracing::info!(status = status.as_u16(), latency_ms, "request finished"),
        Severity::Warn => tracing::warn!(status = status.as_u16(), latency_ms, "request finished"),
        Severity::Error => {
            tracing::error!(status = status.as_u16(), latency_ms, "request finished")
        }
    }
}

/// As a `u64` rather than `Duration::as_millis`'s `u128`, which the JSON
/// formatter would otherwise write out as a string.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, PartialEq, Eq)]
enum Severity {
    Info,
    Warn,
    Error,
}

/// A caller's own mistake (a 4xx) is routine, a refusal worth noticing
/// (403, 429) is a warning, and only a server-side fault (5xx) is an error.
fn severity(status: StatusCode) -> Severity {
    match status {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Severity::Warn,
        status if status.is_server_error() => Severity::Error,
        _ => Severity::Info,
    }
}

/// Attaches the authenticated caller to the current request's span (see
/// [`make_span`]), so every later line logged for it carries it.
pub fn record_user_id(user_id: Uuid) {
    Span::current().record("user_id", display(user_id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str) -> Request<()> {
        Request::builder().uri(path).body(()).unwrap()
    }

    #[test]
    fn health_checks_get_no_span() {
        assert!(make_span(&request("/healthz")).is_none());
    }

    #[test]
    fn other_requests_get_a_span() {
        assert!(!make_span(&request("/login")).is_none());
    }

    #[test]
    fn client_mistakes_are_routine() {
        assert_eq!(severity(StatusCode::OK), Severity::Info);
        assert_eq!(severity(StatusCode::SEE_OTHER), Severity::Info);
        assert_eq!(severity(StatusCode::NOT_FOUND), Severity::Info);
        assert_eq!(severity(StatusCode::UNPROCESSABLE_ENTITY), Severity::Info);
    }

    #[test]
    fn refusals_are_warnings() {
        assert_eq!(severity(StatusCode::FORBIDDEN), Severity::Warn);
        assert_eq!(severity(StatusCode::TOO_MANY_REQUESTS), Severity::Warn);
    }

    #[test]
    fn server_faults_are_errors() {
        assert_eq!(severity(StatusCode::INTERNAL_SERVER_ERROR), Severity::Error);
        assert_eq!(severity(StatusCode::SERVICE_UNAVAILABLE), Severity::Error);
    }
}
