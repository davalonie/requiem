# Architecture

Requiem is one container (`music`) in front of a Navidrome that it does not modify. Everything below refers to the
main [compose.yaml](../compose.yaml). How the server works inside is in
[Server lifecycle](multiplatform/server.md).

## Services

| Service | Image | Role |
| --- | --- | --- |
| `music` | built from [`server/Dockerfile`](../server/Dockerfile) | Requiem: the Rust server, the Svelte web app with Requiem Core (WebAssembly), SQLite and the Python helper |
| `navidrome` | `deluan/navidrome:0.64.2` | Accounts, music libraries, playlists, favourites, scans (Subsonic API) |
| `init`, `convert` | the same as `music` | Two tasks that run before it on each `up` and end at once: folders and technical key; 0.X's data into 1.0's, once |

Only `music` publishes a port (`MUSIC_BIND:MUSIC_PORT`, `127.0.0.1:8000` by default). Put an HTTPS reverse proxy
(or `tailscale serve`) in front of it to reach it from other devices.

At rest there is one process, `requiem-server`. It starts the Python helper (yt-dlp and ytmusicapi) for a search or a
song from outside, and stops it after a minute without work
([modes](installation.md#the-python-helper)). The health check is answered by the server and starts nothing.

All containers run without root, without capabilities and with a read-only file system. `init` is the exception: it
runs as root, without network, to give the folders to the configured owner.

## Networks

| Network | Members | Internal |
| --- | --- | --- |
| `entry` | `music` | no (the published port, and the way out to the providers) |
| `library` | `music`, `navidrome` | yes |

Navidrome has no route to the internet. What Requiem may ask outside, and what it sends, is in
[Providers](multiplatform/providers.md#contract): artist names and catalogue identifiers, never accounts, listens or
lists. `MUSIC_EXTERNAL_PROVIDERS=off` sends nothing.

## Accounts

- A user signs in with their **Navidrome** user and password (or with Authentik, see
  [authentik.md](authentik.md)). Requiem keeps an encrypted per-user Subsonic credential and uses it for every
  library request, also in background jobs.
- Requiem creates the accounts itself through a technical Navidrome administrator: each person is an ordinary
  Navidrome user with a private library. Requiem's own administrator role (who may add people) is kept in its
  database, never as a Navidrome admin, because a Navidrome admin sees every library.
- Each user only sees the library folders Navidrome assigns to them. See [access.md](access.md).

## Data

| Path on the host | Contents |
| --- | --- |
| `runtime/music/` | The music files (mounted in Navidrome and in `music` as `/music`) |
| `runtime/data/` | Requiem's `requiem.db` (accounts, sessions, history, lists, imports), `cache.db` (provider answers, made again if missing) and `credential.key` ([Storage](multiplatform/storage.md)) |
| `runtime/cache/` | Copies of songs from outside and data-saving copies ([playback-and-cache.md](playback-and-cache.md#server-caches)) |
| `runtime/navidrome/` | Navidrome's own data |
| `runtime/keys/` | The technical key generated on the first start by the `init` service |
| `secrets/` | Only credentials brought from a provider (Authentik); never in git |

## The Android app

The app is the same web interface, built in `capacitor` mode and bundled into the APK, running in a Capacitor
WebView. A Kotlin core under it does what a web page cannot: Media3 playback with a notification and lock-screen
controls, the song cache and offline downloads, the session in Android Keystore, and Android Auto. See
[android.md](android.md).

## Where a request goes

| Action | Path |
| --- | --- |
| Browse the library, playlists, favourites | App → Requiem → Navidrome (Subsonic) |
| Play a library song | App → Requiem `/api/stream` → Navidrome, with pacing and an optional lighter copy ([playback-and-cache.md](playback-and-cache.md)) |
| Play a YouTube song | App → Requiem → yt-dlp resolves the audio URL → Requiem relays it in ranged chunks |
| Count a listen | App → Requiem, saved in the user's history (`requiem.db`) |
| Recommendations | Requiem chooses from the history with its own engine, and asks MusicBrainz and ListenBrainz who is similar ([recommendations.md](recommendations.md)) |
| Save a song | Requiem downloads or receives the file → writes it into the user's library folder → asks Navidrome to scan ([library.md](library.md)) |
