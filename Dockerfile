# Build context is this repository:
#
#   docker build -t fyde-store .
#
# Keep the Rust version on rust-toolchain.toml's.
FROM rust:1.98.1-bookworm AS builder

WORKDIR /build
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 fyde \
    && useradd --system --uid 10001 --gid fyde --no-create-home --shell /usr/sbin/nologin fyde

WORKDIR /app
COPY --from=builder /build/target/release/fyde-store /app/fyde-store

# Set DATABASE_URL to the Postgres database to use (created on first start
# if missing), and FYDE_STORE_PUBLIC_URL to the URL browsers reach the store
# at, e.g. https://store.example.com.
EXPOSE 40060

USER 10001:10001
ENTRYPOINT ["/app/fyde-store"]
