# fyde-store

The script store for [fyde](https://github.com/fyde-lab): where the scripts
fyde runs are published, reviewed and served from.

- Anyone can register an account. **The first account registered becomes an
  admin**, so register yours right after the first deployment.
- Users publish scripts (a fyde-scripts folder's `manifest.json`, `script.lua`
  and icon) and manage the ones they uploaded.
- Admins manage every user and script, and review uploads: a script is only
  available to everyone once an admin approved it.
- A public page lists every script with its review status.
- `fyde-server` is started with the store's URL and lists and installs scripts
  from it.

## Running

```sh
cargo run   # http://localhost:40060
```

| Variable | Default | |
|---|---|---|
| `DATABASE_URL` | `postgres://postgres@127.0.0.1:5432/fyde_store` | Created and migrated on start. |
| `FYDE_STORE_ADDR` | `0.0.0.0:40060` | Address to listen on. |
| `FYDE_STORE_PUBLIC_URL` | `http://localhost:<port>` | The URL browsers reach the store at. Forms are only accepted from its origin, and with `https` the session cookie is HTTPS-only. |
| `RUST_LOG` | `info` | |
| `LOG_FORMAT` | `text` | `text` or `json`. |

## The API fyde clients read

fyde-sdk lists and fetches scripts here directly. Unauthenticated, approved
versions only. Every script carries `url`, the address of that exact version.

- `GET /api/v1/scripts`: every script with an approved version, at that
  version, without its source, most recently approved first.
- `GET /api/v1/scripts/{id}`: one script at its approved version, with its
  `source`. 404 if it has none.
- `GET /api/v1/scripts/{id}/versions/{version}`: that version with its
  `source`, if it was approved (cached as immutable): what an installation
  records and runs. 404 otherwise.
- `GET /api/v1/icons/{id}`: an icon's image.

## Publishing from a program

A signed-in user creates an API token on the **API tokens** page
(`/my/tokens`). It's shown once, starts with `fst_`, and acts as that user
until it's revoked.

- `POST /api/v1/publish` with `Authorization: Bearer <token>` and the same
  multipart fields as the upload form: `manifest` (a fyde-scripts
  `manifest.json`), `script` (`script.lua`), and optionally `icon` and `type`.
  It adds a new version to the token user's own script with that name, or
  creates the script. Either way the new version waits for an admin's review.
  If the latest version already holds the same content, nothing is added.
  The answer is `{"id", "version", "status", "changed", "url"}`. A missing or
  invalid token gets a 401, and an invalid upload gets a 422, each with
  `{"error"}`.

```sh
curl -H "Authorization: Bearer $FYDE_STORE_TOKEN" \
  -F manifest=@manifest.json -F script=@script.lua -F icon=@logo.png \
  https://store.example.com/api/v1/publish
```

## Moving fyde-server's scripts here

Once, before fyde-server starts reading from the store: register your admin
account on the store, then

```sh
DATABASE_URL=<store database> fyde-store import-from-server <fyde-server DATABASE_URL> <admin username>
```

It copies every script and icon **keeping their ids and version numbers**
(installations refer to them), public scripts as approved and private ones
as pending review, all owned by that admin. It only reads the server's
database, and running it again skips what's already copied.

Tests need a Postgres role allowed to `CREATE DATABASE`, at
`TEST_DATABASE_URL` (default `postgres://postgres@127.0.0.1:5432/postgres`).
