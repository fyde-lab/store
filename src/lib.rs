mod domains;
pub mod import;
#[cfg(test)]
mod testing;
mod tools;
mod web;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use sqlx::PgPool;
use tokio::net::TcpListener;

use domains::api_tokens::{DefaultApiTokensService, PostgresApiTokensStorage};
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

/// Every domain service, wired on one pool.
pub(crate) struct Services {
    pub users: Arc<DefaultUsersService>,
    pub sessions: Arc<DefaultSessionsService>,
    pub api_tokens: Arc<DefaultApiTokensService>,
    pub scripts: Arc<DefaultScriptsService>,
    pub icons: Arc<DefaultIconsService>,
}

/// Wires every domain service on `pool`. Shared by the web app and the
/// import, so both go through identical wiring.
pub(crate) fn services(pool: PgPool) -> Result<Services, String> {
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
    let api_tokens = Arc::new(DefaultApiTokensService::new(
        Arc::new(PostgresApiTokensStorage::new(pool.clone())),
        Arc::new(DefaultTokenProvider),
        uuids.clone(),
        clock.clone(),
        transactor.clone(),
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
        api_tokens.clone(),
        scripts.clone(),
        passwords,
        transactor,
        uuids,
        clock,
    ));

    Ok(Services {
        users,
        sessions,
        api_tokens,
        scripts,
        icons,
    })
}

/// The web app on `pool`. Shared by [`run`] and the web tests.
pub(crate) fn app(pool: PgPool, config: WebConfig) -> Result<Router, String> {
    let Services {
        users,
        sessions,
        api_tokens,
        scripts,
        icons,
    } = services(pool)?;
    Ok(web::router(AppState {
        users,
        sessions,
        api_tokens,
        scripts,
        icons,
        config: Arc::new(config),
    }))
}

/// Copies fyde-server's scripts and icons, read from its database at
/// `server_database_url`, into the store at `database_url`, owned by the
/// admin `owner`. See [`import`].
pub async fn import_from_server(
    database_url: &str,
    server_database_url: &str,
    owner: &str,
) -> Result<import::Report, Box<dyn std::error::Error + Send + Sync>> {
    let pool = postgres::connect(database_url)
        .await
        .map_err(|err| format!("failed to connect to the store's database: {err}"))?;
    let server = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(server_database_url)
        .await
        .map_err(|err| format!("failed to connect to fyde-server's database: {err}"))?;
    let services = services(pool)?;
    Ok(import::run(&services, &server, owner).await?)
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
