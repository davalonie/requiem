# Architecture

Requiem is one container (`music`) in front of upstream services that it does not modify. Everything below
refers to the main [docker-compose.yml](../docker-compose.yml).

## Services

| Service | Image | Role |
| --- | --- | --- |
| `music` | built from [`middleware/`](../middleware) | Requiem: FastAPI server, the Svelte web app, imports, streaming, the adapters to the other services |
| `navidrome` | `deluan/navidrome:0.64.2` | Accounts, music libraries, playlists, favourites, scans (Subsonic API) |
| `aurral` | `ghcr.io/lklynet/aurral:2.13.0` | Recommendations: weekly flow and similar artists |

Only `music` publishes a port (`MUSIC_BIND:MUSIC_PORT`, `127.0.0.1:8000` by default). Put an HTTPS reverse proxy
(or `tailscale serve`) in front of it to reach it from other devices.

## Networks

Each upstream service lives on its own internal Docker network, and only `music` joins all of them:

| Network | Members | Internal |
| --- | --- | --- |
| `entry` | `music` | no (the published port) |
| `library` | `music`, `navidrome` | yes |
| `recommendations` | `music`, `aurral` | yes |

Internal networks have no route to the internet. Aurral still needs to reach metadata providers; with the
optional [metadata overlay](../compose.metadata.yaml) it does so through a CONNECT gateway inside `music` that only
allows `ws.audioscrobbler.com` (Last.fm), `api.deezer.com`, `musicbrainz.org` and `lidarrapi.brainzmash.cc` on
port 443. TLS stays end to end.

## Accounts

- A user signs in with their **Navidrome** user and password (or with Authentik, see
  [authentik.md](authentik.md)). Requiem keeps an encrypted per-user Subsonic credential and uses it for every
  library request, also in background jobs.
- Requiem creates the accounts itself (`homelab/accounts.py`) through a technical Navidrome administrator: each
  person is an ordinary Navidrome user with a private library, plus an Aurral account linked to their history.
  Requiem's own administrator role (who may add people) is kept in its database, never as a Navidrome admin,
  because a Navidrome admin sees every library.
- Each user only sees the library folders Navidrome assigns to them. See [access.md](access.md).

## Ports inside `music`

| Port | Listener | Who uses it |
| --- | --- | --- |
| 8000 | `main:app` | Browsers and the Android app: the public API, the web app and `/health` |
| 8001 | `internal_main:app` | Aurral only, never published: a read-only view of a user's top artists from Requiem's own history (in the Koito-compatible format Aurral reads), behind a random per-user URL |

## Data

| Path on the host | Contents |
| --- | --- |
| `runtime/music/` | The music files (mounted in Navidrome and in `music` as `/music`) |
| `runtime/music-app/` | Requiem's SQLite database `requiem.db` (sessions, imports, generated playlists) |
| `runtime/cache/` | Server caches (authorized HTTP audio, data-saving copies) |
| `runtime/navidrome/`, `runtime/aurral/` | Each upstream service's own data |
| `runtime/keys/` | Technical keys generated on the first start by the `init` service (`python -m homelab.setup`) |
| `secrets/` | Only credentials brought from a provider (Last.fm, Authentik); never in git |

## The Android app

The app is the same web interface, built in `capacitor` mode and bundled into the APK, running in a Capacitor
WebView. A Kotlin core under it does what a web page cannot: Media3 playback with a notification and lock-screen
controls, the song cache and offline downloads, the session in Android Keystore, and Android Auto. See
[android.md](android.md).

## Where a request goes

| Action | Path |
| --- | --- |
| Browse the library, playlists, favourites | App → Requiem → Navidrome (Subsonic) |
| Play a library song | App → Requiem `/api/stream` → the file, with pacing and an optional lighter copy ([playback-and-cache.md](playback-and-cache.md)) |
| Play a YouTube song | App → Requiem → yt-dlp resolves the audio URL → Requiem relays it in ranged chunks |
| Count a listen | App → Requiem, saved in the user's history (`runtime/music-app/music.db`) |
| Recommendations | Aurral reads top artists from port 8001 → Requiem builds playlists from Aurral's results ([recommendations.md](recommendations.md)) |
| Save a song | Requiem downloads or receives the file → writes it into the user's library folder → asks Navidrome to scan ([library.md](library.md)) |
