# CLAUDE.md

`fyde-store` is the script store: a Rust web service (axum + Postgres, HTML pages rendered on
the server with askama) where users register, publish scripts and admins review them.
fyde clients (`../sdk`) list and fetch approved scripts from it directly. Its stack, layering and conventions
mirror `../server`'s: read `../server/CLAUDE.md` for anything not covered here.

## Commands

```sh
cargo build
cargo test [name]                            # needs a reachable Postgres (see below)
cargo fmt
cargo clippy --all-targets -- -D warnings    # what CI runs (also: cargo fmt --check, cargo deny check)
cargo run                                    # http://localhost:40060
```

- Dev shell: `shell.nix` via direnv. Rust version from `rust-toolchain.toml`, kept on
  `../server`'s.
- Runtime env: see README.md (`DATABASE_URL`, `FYDE_STORE_ADDR`, `FYDE_STORE_PUBLIC_URL`,
  `RUST_LOG`, `LOG_FORMAT`).
- Tests: storage and web tests create a throwaway, migrated database each via
  `tools::postgres::TestDatabase` (`TEST_DATABASE_URL`, default
  `postgres://postgres@127.0.0.1:5432/postgres`; use `127.0.0.1`, not `localhost`).

## Architecture

`src/lib.rs`'s `app` wires every service on a `PgPool` into `web::router`; `run` serves it.
Domains live in `src/domains/<name>/`, laid out like `../server`'s:

- `models.rs` — plain structs (no logic), input structs deriving `validator::Validate`, and the
  `#[cfg(test)]` `Fake*` builders.
- `mod.rs` — re-exports, the domain's error enum + `Result`, and its `Service` trait.
- `service.rs` — `Default*Service`: **all business logic**, depending only on injected
  `Arc<dyn Trait>`s.
- `storage_postgres.rs` — `*Storage` trait + Postgres impl: SQL and row mapping only, every
  query on `self.connection().await?` (joins the caller's `Transactor` unit of work).

`src/web/` is the transport adapter (like `../server`'s `grpc_handler.rs` files): forms to
domain inputs, results to pages (`templates/`), nothing else. Which pages need an account or
the admin role is decided once by the extractors in `web/auth.rs` (`CurrentUser`, `SignedIn`,
`Admin`, the role re-read on every request): never check a role in a handler. Rules about one
script (owner or admin) are the `scripts` service's, given the session's `Actor`; it also
tells the pages what the viewer may do (`ScriptDetails::can_manage`,
`VersionDetails::can_review`), so handlers never re-derive it.

`src/tools/` is copied from `../server` where it exists there (`transactor`, `postgres`,
`clock`, `uuid`, `token`): keep them in step.

## Rules

- **Accounts.** Passwords are Argon2id PHC strings (`tools::password`), hashed on the blocking
  pool, at most `MAX_CONCURRENT_HASHES` at once, and outside any unit of work. Login verifies
  against a dummy hash for unknown usernames and answers the same `InvalidCredentials` either
  way. The first user to register is made an admin (`users::register`, inside one unit of
  work). An admin can't change its own role nor delete itself, so there's always one.
- **Sessions.** The cookie (`fyde_store_session`) is `HttpOnly`, `SameSite=Lax`, `Secure`
  behind https, and lasts `SESSION_TTL`. Only the token's SHA-256 is stored. Logging in
  replaces the browser's previous session; deleting a user deletes its sessions.
- **API tokens** (`api_tokens`, `/my/tokens`) let a program act as their user on the write
  API: `fst_`-prefixed, shown once, only their SHA-256 stored, at most `MAX_API_TOKENS` per
  user, lasting until revoked or the user is deleted. `web/auth.rs`'s `ApiUser` reads them
  from `Authorization: Bearer` (never the cookie) and re-reads the user every request.
- **Scripts and review.** A script is an id + owner; every upload is a new version
  (`script_versions`, numbered from 1) that starts `pending`. Only an admin reviews, only the
  latest version, only while pending; rejecting needs a note. A new upload supersedes a
  still-pending one. What fyde is served is the latest `approved` version, so a pending or
  rejected update never hides it. Unapproved versions (their source included) and review notes
  are only shown to the owner and admins. Content bounds mirror `../server`'s
  `admin::ScriptContent`: keep them in step. Uploads are a fyde-scripts folder's
  `manifest.json` + `script.lua` (+ icon), read by `scripts::manifest`. Deleting a user hands
  its scripts to the deleting admin.
- **The API** (`web/api.rs`, `/api/v1/...`). Its reads are what `../sdk` reads:
  unauthenticated, approved versions only (`ScriptsService::list_live`/`fetch_live`, and
  `fetch_version` with no viewer for `/scripts/{id}/versions/{version}`, cached immutable).
  Every script carries `url`, its exact version's address, which installations record and
  run from: it must keep serving that version while the script exists. Never change a
  field's name or meaning: deployed clients parse it. Its one write, `POST /api/v1/publish` (an `ApiUser`, the upload form's multipart
  fields), is `ScriptsService::publish`: a new version of the token user's own script with
  that name (or a new script), pending review, and nothing when the latest version already
  holds the same content. `../scripts`' `publish` calls it.
- **Import** (`src/import.rs`, `fyde-store import-from-server`): copies `../server`'s `scripts`
  and `icons` tables keeping ids and version numbers (clients' installations refer to them), so
  never renumber an imported version. It only reads the server's database.
- **Icons** are PNG/JPEG/WebP only (magic bytes, `icons::image_type`), at most 1 MiB, deduped
  by SHA-256, never changed, served `immutable` with the type read from their bytes.
- **CSRF.** Every non-GET request must come from `FYDE_STORE_PUBLIC_URL`'s origin
  (`web/security.rs`). Pages send a strict CSP: no inline scripts or styles, no framing.
- **Never log** request headers (the cookie is the session), passwords, or tokens. Types
  carrying one implement `Debug` by hand and redact it.
- Schema only via new files in `migrations/`. `UUID` ids, timestamps as Unix seconds in
  `BIGINT`, `$1` placeholders, literal SQL strings only (sqlx refuses dynamic ones).
- Errors: one `thiserror` enum per domain with a `Storage(String)` variant carrying context.
  `unwrap`/`expect`/`dbg!`/`todo!` are denied outside tests.
- Tests: `service.rs` tests use only `mockall` mocks and `FakeTransactor`; storages test
  against a real `TestDatabase`; `web/tests.rs` drives the whole app through the router.
