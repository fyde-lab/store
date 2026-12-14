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

## The API fyde-server reads

Unauthenticated, approved versions only:

- `GET /api/v1/scripts`: every script with an approved version, at that
  version, without its source, most recently approved first.
- `GET /api/v1/scripts/{id}`: one script at its approved version, with its
  `source`. 404 if it has none.
- `GET /api/v1/icons/{id}`: an icon's image.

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
