mod domains;
#[cfg(test)]
mod testing;
mod tools;
mod web;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use sqlx::PgPool;
use tokio::net::TcpListener;

use domains::icons::{DefaultIconsService, PostgresIconsStorage};
use domains::scripts::{DefaultScriptsService, PostgresScriptsStorage};
use domains::sessions::{DefaultSessionsService, PostgresSessionsStorage};
use domains::users::{DefaultUsersService, PostgresUsersStorage};
use tools::clock::DefaultClockProvider;
use tools::password::Argon2PasswordHasher;
use tools::postgres;
use tools::token::DefaultTokenProvider;
use tools::transactor::PostgresTransactor;
use tools::uuid::DefaultUuidProvider;
use web::AppState;

pub use tools::logging::init as init_logging;
pub use web::WebConfig;

/// Wires every domain service on `pool` into the web app. Shared by [`run`]
/// and the web tests, so both go through identical wiring.
pub(crate) fn app(pool: PgPool, config: WebConfig) -> Result<Router, String> {
    let transactor = Arc::new(PostgresTransactor::new(pool.clone()));
    let uuids = Arc::new(DefaultUuidProvider);
    let clock = Arc::new(DefaultClockProvider);
    let passwords = Arc::new(Argon2PasswordHasher::new().map_err(|err| err.to_string())?);

    let sessions = Arc::new(DefaultSessionsService::new(
        Arc::new(PostgresSessionsStorage::new(pool.clone())),
        Arc::new(DefaultTokenProvider),
        uuids.clone(),
        clock.clone(),
    ));
    let icons = Arc::new(DefaultIconsService::new(
        Arc::new(PostgresIconsStorage::new(pool.clone())),
        transactor.clone(),
        uuids.clone(),
        clock.clone(),
    ));
    let scripts = Arc::new(DefaultScriptsService::new(
        Arc::new(PostgresScriptsStorage::new(pool.clone())),
        icons.clone(),
        transactor.clone(),
        uuids.clone(),
        clock.clone(),
    ));
    let users = Arc::new(DefaultUsersService::new(
        Arc::new(PostgresUsersStorage::new(pool)),
        sessions.clone(),
        scripts.clone(),
        passwords,
        transactor,
        uuids,
        clock,
    ));

    Ok(web::router(AppState {
        users,
        sessions,
        scripts,
        icons,
        config: Arc::new(config),
    }))
}

/// Connects to `database_url` (creating and migrating it if needed) and
/// serves the store on `addr` until the process is stopped.
pub async fn run(
    addr: SocketAddr,
    database_url: &str,
    config: WebConfig,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let pool = postgres::connect(database_url)
        .await
        .map_err(|err| format!("failed to connect to the database: {err}"))?;
    let app = app(pool, config)?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| format!("failed to listen on {addr}: {err}"))?;
    tracing::info!(%addr, "serving the store");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|err| format!("server error: {err}").into())
}
