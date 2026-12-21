# Rust server lifecycle

[Plan](README.md) · [Storage](storage.md) · [Server issue](https://github.com/davalonie/requiem/issues/75)

## Run in a local lab

From the repository root with the pinned Rust toolchain, run `cargo run --locked -p requiem-server`.
The binary creates a fresh 1.0 data directory by default. Keep the 0.X installation separate.
Conversion of the two 0.X databases belongs to #90. See [accounts and sessions](accounts.md) for
setup, external Navidrome, login, renewal and OIDC. The server starts without Python.

If a Svelte build already exists in `frontend/dist`, the server serves its files. Otherwise
run the frontend build first for browser tests. Use only a trusted build directory without
symlinks to private files. WASM modules placed under this directory are served as
`application/wasm`. HTML allows WASM compilation in its Content Security Policy. The web
adapter and the generated JS bindings are a separate step in #68. Existing Svelte features
that require other API routes still need those routes to be ported.

| Environment variable | Default | Scope |
| --- | --- | --- |
| REQUIEM_LISTEN | 127.0.0.1:8080 | HTTP listener |
| REQUIEM_DATA_DIR | runtime/1.0 | Directory for both SQLite files |
| REQUIEM_WEB_DIR | frontend/dist | Public build files only |
| MUSIC_DIR | /music | Private library folders and disk usage sample |
| MUSIC_PUBLIC_ORIGIN | HTTP origin of Host | Set the actual public origin behind a TLS proxy |
| NAVIDROME_URL | http://navidrome:4533/ | Library client origin |
| REQUIEM_STORE_QUEUE | 256 | Admission slots per queue per file |
| REQUIEM_STORE_READERS | 4 | Read connections per file |
| REQUIEM_SQLITE_CACHE_KIB | 8192 | SQLite page cache per connection |
| REQUIEM_SQLITE_HEAP_BYTES | 100663296 | SQLite heap for the process |
| REQUIEM_CACHE_BYTES | 256000000 | Maintenance target for cache.db |

## Contract

- `GET /health` and `GET /api/version` return the public 0.X shapes without querying the
  databases or providers. The frozen differential tests check the response headers too.
- `GET /api/stats` accepts a valid 1.0 session through `X-Session-Id` or the
  `music_session` cookie with `X-Music-Client: web` and a matching Origin when present.
  Check the account and expiration again after sampling. A differing `X-Music-Owner`
  yields a conflict. The query string cannot authenticate this route.
- The existing `disk`, `ram` and `cpu_percent` fields measure the music filesystem and
  Linux host. RAM used is total minus available. CPU uses a 200 ms interval. If readable,
  `cgroup` adds v2 memory in bytes (`current`, `limit`, `anon`, `file`, `kernel` and
  `working_set`, calculated as current minus inactive file pages). An unavailable group,
  unknown counter or unlimited maximum is null. A failed disk lookup returns zeros.
- API responses are private and non-cacheable. HTML, scripts, stylesheets and WASM require
  revalidation. Request bodies have a 1 MiB default limit. A handler has 15 seconds to provide
  response headers. Future media and import routes need their own limits.
- Stats errors use the shared `ContractError` JSON (`code` and `retryable`).
  Saturation yields HTTP 503 with `Retry-After: 1`. No request URL, cookie, credential,
  SQLite message or upstream error body is included in these errors or access logs.

## Resource ownership

On Unix the server locks its data directory for its lifetime. Both files pass the read-only
preflight before the writer threads start. Unresolved conversions and broken foreign keys
prevent activation. Running jobs are marked interrupted before serving. Queued work stays
queued for #85. Maintenance runs at startup and once per hour, using persisted task deadlines.

The server owns two reusable HTTP pools. OIDC uses the configured identity origin and shares the public request budget. Only the configured library origin may receive a
library call. Catalogue requests are restricted to the provider's HTTPS host and the two
public headers defined in #86. Automatic redirects and system proxies are disabled. The
metadata transport uses 8 library and 4 catalogue slots, a 3 s connection deadline, a 15 s
overall ceiling, a 2 MiB response limit and at most two idle connections per host for 30 s.
It does not fetch artwork or stream music. Provider selection and mandatory catalogue quotas
still belong to the broker. The service does not initiate a network refresh on startup.

SIGTERM and Ctrl-C stop admission, cancel HTTP work and allow five seconds to drain HTTP
connections. The server waits for maintenance and any blocking samples already started.
A disconnected client releases its request, while a running sample holds one of two slots
until the blocking work ends. SQLite workers drain accepted writes before closing their files.
The five seconds apply to HTTP, not to the total time to finish a database transaction.

Run `cargo test --locked -p requiem-store -p requiem-server` for temporary-database tests,
loopback requests, simulated upstream stalls, shutdown, disconnection and reference checks.
