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
| MUSIC_SOURCES_FILE | unset | JSON catalogue of sources the administrator authorised |
| MUSIC_YOUTUBE_CAPABILITIES | unset | Comma list of `stream`, `offline`, `cache`, `persist` for YouTube |
| MUSIC_ALLOW_HTTP_SOURCES | false | `true` lets authorised sources use plain HTTP |
| MUSIC_FREE_SPACE_RESERVE_BYTES | 1073741824 | Free space a save must leave on the music filesystem |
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
- API responses are private and non-cacheable, except library covers (see below). HTML,
  scripts, stylesheets and WASM require revalidation. Request bodies have a 1 MiB default
  limit, 64 KiB on library routes. A handler has 15 seconds to provide response headers;
  `POST /api/rescan` has 30, `DELETE /api/track/{id}` 90 and `POST /api/sources/{id}/save` 300.
- Errors use the shared `ContractError` JSON (`code` and `retryable`). Where 0.X clients show
  the server's reason (scan failure, removal refused, preference limit), a `detail` text is
  added with the 0.X wording.
  Saturation yields HTTP 503 with `Retry-After: 1`. No request URL, cookie, credential,
  SQLite message or upstream error body is included in these errors or access logs.

## Library (#78)

These routes need a valid session and act with that session's own Navidrome credential. No
route forwards a credential sent by the client.

- `GET|POST /api/library/{verb}` forwards one Subsonic call. Only the verbs the clients use and
  read-only browsing verbs pass. Administration, scanning, sharing, podcasts, radio, jukebox,
  `stream` and `download` answer 400. This is a declared difference: 0.X forwarded any verb.
  Parameters keep their order and repetitions. `u`, `t`, `s`, `p`, `v`, `c`, `f` and session
  parameters sent by the client are dropped and the session's credential is added.
  Answers are at most 8 MiB and are streamed. The session is checked again before answering:
  a session revoked mid-call gets 401, not the library's answer.
- Covers (`getCoverArt`) keep the library's `ETag` and `Last-Modified` and answer 304 to a
  revalidation. A versioned id (`al-…_hex`) is cached privately for a year, any other for a
  week. `requiem-art-<hex>` serves a playlist cover stored by Requiem to whoever can see the
  playlist. Deleting the playlist deletes its cover.
- `requiemArtists` and `requiemArtist` list each performer of a collaboration on their own page.
  The index is built once per account, kept 60 s for at most four accounts and never above
  10,000 songs.
- `getAlbumList2` with `X-Requiem-Albums: 1` names the album of singles (`defaultAlbum`).
- Requests to one playlist from one account are serialised, so two edits cannot interleave.
- `GET|PUT /api/track-preferences`: favourites and ratings of tracks outside Navidrome. Each
  preference keeps the track as that account reported it, so two accounts naming the same
  video differently each see their own title. Navidrome tracks answer 400: their favourites and
  ratings stay in Navidrome.
- `GET /api/sources` lists the authorised catalogue, reloaded when the file changes; malformed
  entries are skipped instead of failing the list (declared difference). Capabilities answer
  per source. `POST /api/sources/{id}/save` needs `persist`, downloads at most 64 MiB of audio,
  converts it with `ffmpeg` into a tagged MP3 and stores one copy under `.store`. Every library
  saving the same source gets a hard link to that copy, so it is downloaded once.
- `POST /api/rescan` asks Navidrome for a scan as the technical administrator and answers
  `done` or `requested`.
- `DELETE /api/track/{id}` removes a song from the caller's own library only, then scans that
  folder until Navidrome stops listing it. A song another library also has answers 423 and is
  kept, as in 0.X.

Saving and removal need a managed installation where the account owns its library;
otherwise they answer 403. The proxy, preferences and rescan also work with an external
Navidrome, where a scan needs the person to be a Navidrome administrator. Unfinished copies and copies no library links any more are swept
from `.store` at startup.

`tools/lab/library_lab.py` runs these routes against a real Navidrome 0.64.2 container and the
built server in managed mode. Everything is temporary and on loopback. It sets up two accounts,
saves from an authorised loopback source, and checks isolation, sharing, 423, removal,
covers with their validators, the performer index, the scan and revocation. The server runs
under `strace -e trace=connect`, and the run fails if it connects to anything but the
configured Navidrome and source.

## Listening history (#80)

- `POST /api/listening/events` keeps one confirmed play and answers 202. The rules are 0.X's:
  - A play counts from half the song or four minutes, whichever comes first.
  - Songs shorter than 30 s never count.
  - The play started at most 90 days ago and lasted no longer than the time since.
  - The client's event id identifies the play within the account. A retry with the same
    content answers `duplicate: true`. Other content under the same id answers 409 with the
    detail the web reads.
  - The session is checked before the payload and again inside the write.
  - A Navidrome song is described by that person's library before it is kept. A song gone
    from the library (code 70) still counts. If Navidrome cannot answer, the result is 502
    and the client retries later.
  - No provider is asked anything.
- `GET /api/listening/summary?period=week|month|year|always&tz=<IANA>` builds the totals,
  the chart series, the 40 most recent plays and the complete rankings of artists, songs and
  albums:
  - Days, weeks (from Monday) and months start at midnight in the listener's zone, across
    clock changes. An unknown zone is UTC.
  - A credit counts for its first performer.
  - The album of singles is not ranked.
  - Answers above 1 KiB are compressed with gzip when the client accepts it.
- Plays are read in 0.X's order, by event id, which settles ties the same way: the song that
  stands for an artist and the report that names a ranked song or album.
- Request bodies are parsed with exact floats (`float_roundtrip`). Without it, 6 % of random
  17-digit times parsed one unit away, and the hash of a resent play would no longer match.
- Measured with `tools/lab/listening_bench.py`. The run used 100,000 synthetic plays, 90,000
  of them for the measured account, spread over three years, with the same plays in both
  layouts. Both sides returned the same results for every period before anything was timed.
  Each period ran in a fresh process, Europe/Madrid, as the median of 7 runs:

  | Period | Answer | 0.X | 1.0 | Peak memory growth 0.X / 1.0 |
  |---|---|---|---|---|
  | week | 165 KB | 151 ms | 2.3 ms | 3.7 / 4.8 MB |
  | month | 618 KB | 170 ms | 10.8 ms | 5.5 / 6.3 MB |
  | year | 3.2 MB | 498 ms | 133 ms | 17.0 / 14.4 MB |
  | always | 3.9 MB | 1,165 ms | 416 ms | 20.3 / 16.6 MB |

  1.0's growth includes the serialised answer and 0.X's does not. Each distinct report is held
  once, whatever the number of rankings and recent plays that show it.
- Declared differences:
  - Plays are kept to the millisecond.
  - The artist identities and the discovery quarantine that 0.X fed for Aurral are not written.
- Covered by:
  - the `listening` and `listening-zones` reference scenarios, the second crossing both
    2026 clock changes, the date line and a play delivered 87 days late;
  - the module's tests;
  - the Navidrome lab, which checks the library's description of a song, a resend and the
    isolation of summaries.

## Playlists (#79)

- `/api/mixed-playlists` keeps playlists that mix library songs and outside tracks.
  - Each playlist belongs to one account. Every write names the revision it read: a stale one
    answers 409 and changes nothing.
  - Name, revision and entries change in one transaction. Of two editors saving the same
    revision, one wins and the other is told to reload.
  - Entries keep their id, order and repetitions, and the track as this account reported it.
    Two performers with the same name stay apart.
  - An account holds at most 200 playlists, and a playlist at most 500 entries.
  - The list answers summaries: the first four entries name the artwork mosaic.
  - `export-navidrome` creates a Navidrome copy of the library songs and counts the rest as
    omitted.
- `POST /api/playlists/{id}/edit` replaces the songs of one's own Navidrome playlist.
  - The edit compares the songs the client last saw. A retry of an edit already applied
    answers as done, and a stale one answers 409.
  - Removing every song goes by position, because Navidrome reads a missing `songId` as "keep".
  - The app's `preview|` and `external|` ids are refused (422), as 0.X did. Navidrome would
    drop them without saying so.
- `GET /api/playlists/membership` and `PUT /api/playlists/{id}/membership` say and change which
  of one's own Navidrome playlists hold a song.
  - The index is refreshed per playlist when Navidrome's `changed` or `songCount` moves.
  - It is rebuilt after a song is removed, because Navidrome hides the song without moving
    either value.
  - At most eight accounts are indexed at a time.
- `PUT /api/playlist-covers/{kind}/{id}` turns a JPEG, PNG or WebP upload into an upright JPEG
  of at most 640×640.
  - Uploads are limited to 8 MiB and 24 megapixels.
  - This is the one route outside the 1 MiB request limit, and its time budget is 120 s.
  - A JPEG is decoded at a reduced scale, as PIL's `draft` did for 0.X. A PNG or WebP is
    decoded in full, one upload at a time.
  - Measured in the Navidrome lab on a debug build: a 24-megapixel JPEG raised the server's
    peak memory by 3 MB and took 0.5 s. Decoding it in full had raised it by 73 MB and taken
    4 s.
- `/api/recent-playlists` remembers the last playlists played (`local`, `mixed`, `generated`).
  Android 0.2.0 does not receive generated ones.
- Edits of one Navidrome playlist run one at a time, whether they come through these routes or
  through the library proxy. Each one invalidates that playlist in the membership index.
- Covered by:
  - the `playlists` and `playlists-native` reference scenarios;
  - the module's tests: two editors, repeated tracks, same-named performers, a revoked source,
    covers and limits;
  - the Navidrome lab. It checks edits with a repeated song, a stale editor, the last song,
    membership, a private cover and export against Navidrome 0.64.2.
- Declared difference: covers are encoded by the image crate, not PIL, so their bytes and ids
  differ for the same picture.

## Python helper (#81)

`server/helper/requiem_helper.py` is the only Python left: yt-dlp, and later ytmusicapi. The
server (`server/src/helper`) starts it, queues work for it, cancels it and stops it.

- **Protocol 1.** JSON lines on stdin and stdout.
  - The helper greets with its protocol.
  - Each operation has an id, and can answer progress, a result or a typed error
    (`invalid`, `unavailable`, `transient`, `failed`, `cancelled`).
  - The server can cancel one operation or shut the helper down.
  - The helper keeps the protocol on descriptors its children do not inherit. A child left
    behind, such as ffmpeg, would otherwise keep the pipe open, and a crash would go unseen.
    The tests found this.
- **Accounts.** The helper never receives an account or a session. The server checks
  permissions first. Each account has at most 2 operations running, so one person's import
  does not hold back another's playback.
- **Queue.** At most 3 operations run, and at most 64 wait (beyond that: busy, retryable).
  Playback goes first, then prefetching, then imports. A deadline answers `timedOut` and
  cancels the operation in the helper; so does a caller that goes away.
- **Modes**, `REQUIEM_HELPER_MODE`:
  - `ondemand`: the helper stops when nothing runs.
  - `idle`, the default: it stops 60 s after the last operation ended
    (`REQUIEM_HELPER_IDLE_SECONDS`). A running download is never stopped by the timer.
  - `persistent`: it is started at once and after a crash.
- **One instance.** Concurrent first requests share one start. A request that arrives while
  the helper stops waits, then starts a new one.
- **Failures.**
  - When the helper dies, every pending operation fails as `crashed` (retryable).
  - Its process group is killed, children included, and its temporary folder (`TMPDIR`,
    under the data directory) is removed.
  - Three crashes in a minute pause new starts for 30 s.
- **Stream locations** stay in Rust. They are kept until 10 minutes before the provider's
  expiry, and at most 6 hours. Concurrent requests for one video share one resolution.
  They are served after the helper has stopped.
- **Configuration.** `REQUIEM_HELPER_PYTHON`, `REQUIEM_HELPER_SCRIPT`,
  `REQUIEM_HELPER_WORKERS`, and 0.X's `YTDLP_COOKIES_FILE`. The cookie file is copied into
  the instance's folder, because yt-dlp rewrites it.
- **Covered by** `helper::tests`, which runs the real script with test operations
  (`fake_ops.py`):
  - a fake clock for the idle time;
  - a slow download;
  - a crash with a child process and a temporary file;
  - repeated crashes;
  - a request during a stop;
  - priorities and two accounts;
  - deadlines and dropped callers;
  - shared and kept stream locations.
- **Measured** on 21-12-2026 with yt-dlp 2026.10.26 and Python 3.12
  (`helper::tests::measure`, with a video that played in the provider study):

  | Measure | Value |
  | --- | --- |
  | Cold start, until the helper greets | 255–655 ms (two runs) |
  | Peak memory of the helper | 40 MB idle, 62 MB after one resolution |
  | First resolution | 1.6 s |
  | Resolution from the kept location | 24 µs |
  | Stop | 249 ms |
  | Python processes and temporary folders left | none |
- **Not yet.**
  - Search, artists and albums are #82; streaming is #83; downloads and imports are #85.
    Each adds its operations to the helper.
  - The image (#91) must ship the script with yt-dlp and ytmusicapi.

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
A library call waits up to 10 s for a free slot instead of failing, so a grid of covers
queues. Library answers forwarded to clients use the 8 MiB limit above. Authorised sources
have a third client with two slots, no proxy and no redirects; it never streams music. Provider selection and mandatory catalogue quotas
still belong to the broker. The service does not initiate a network refresh on startup.

SIGTERM and Ctrl-C stop admission, cancel HTTP work and allow five seconds to drain HTTP
connections. The server waits for maintenance and any blocking samples already started.
A disconnected client releases its request, while a running sample holds one of two slots
until the blocking work ends. SQLite workers drain accepted writes before closing their files.
The five seconds apply to HTTP, not to the total time to finish a database transaction.

Run `cargo test --locked -p requiem-store -p requiem-server` for temporary-database tests,
loopback requests, simulated upstream stalls, shutdown, disconnection and reference checks.
