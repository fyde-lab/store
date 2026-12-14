use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    if let Err(err) = fyde_store::init_logging() {
        eprintln!("fyde-store: {err}");
        std::process::exit(1);
    }

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres@127.0.0.1:5432/fyde_store".to_string());
    let addr = match std::env::var("FYDE_STORE_ADDR").ok().as_deref() {
        None | Some("") => SocketAddr::from(([0, 0, 0, 0], 40060)),
        Some(addr) => match addr.parse() {
            Ok(addr) => addr,
            Err(err) => {
                eprintln!("fyde-store: invalid FYDE_STORE_ADDR {addr:?}: {err}");
                std::process::exit(1);
            }
        },
    };
    // Where browsers reach the store: forms must come from this origin, and
    // the session cookie is HTTPS-only when it's https.
    let public_url = std::env::var("FYDE_STORE_PUBLIC_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| format!("http://localhost:{}", addr.port()));
    let config = match fyde_store::WebConfig::from_public_url(&public_url) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("fyde-store: invalid FYDE_STORE_PUBLIC_URL: {err}");
            std::process::exit(1);
        }
    };

    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting fyde-store");

    if let Err(err) = fyde_store::run(addr, &database_url, config).await {
        tracing::error!(error = %err, "store stopped");
        std::process::exit(1);
    }
}
