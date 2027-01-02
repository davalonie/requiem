# Rust server lifecycle

[Plan](README.md) · [Storage](storage.md) · [Server issue](https://github.com/davalonie/requiem/issues/75)

## Run in a local lab

From the repository root with the pinned Rust toolchain, run `cargo run --locked -p requiem-server`.
The binary creates a fresh 1.0 data directory by default. Keep the 0.X installation separate:
`requiem-convert` creates the 1.0 folder from its data ([conversion](conversion.md)). See
[accounts and sessions](accounts.md) for setup, external Navidrome, login, renewal and OIDC. The server starts without Python.

If a Svelte build already exists in `frontend/dist`, the server serves its files. Otherwise
run the frontend build first for browser tests. Use only a trusted build directory without
symlinks to private files. WASM modules placed under this directory are served as
`application/wasm`. HTML allows WASM compilation in its Content Security Policy
(`'wasm-unsafe-eval'`). The browser's player runs Requiem Core as WebAssembly
([web plan](web.md)), so 0.X's policy without it cannot serve this web. Existing Svelte
features that require other API routes still need those routes to be ported.

An empty variable counts as not set. The image sets the folders and the listener; the variables a
person may want are in the [installation guide](../installation.md#2-choose-the-options), with units.

| Environment variable | Default | Scope |
| --- | --- | --- |
| REQUIEM_LISTEN | 127.0.0.1:8080 | HTTP listener |
| REQUIEM_DATA_DIR | runtime/1.0 | Directory for both SQLite files |
| REQUIEM_WEB_DIR | frontend/dist | Public build files only |
| MUSIC_DIR | /music | Private library folders and disk usage sample |
| MUSIC_PUBLIC_ORIGIN | HTTP origin of Host | Set the actual public origin behind a TLS proxy |
| NAVIDROME_URL | http://navidrome:4533/ | Library client origin |
| MUSIC_SOURCES_FILE | unset | JSON catalogue of sources the administrator authorised |
| MUSIC_YOUTUBE_CAPABILITIES | unset | Comma list of `stream`, `offline`, `cache`, `persist` for YouTube. `cache` lets the server keep its songs on disk |
| MUSIC_ALLOW_HTTP_SOURCES | false | `true` lets authorised sources use plain HTTP |
| MUSIC_FREE_SPACE_RESERVE_BYTES | 1073741824 | Free space a save must leave on the music filesystem |
| REQUIEM_STORE_QUEUE | 256 | Admission slots per queue per file |
| REQUIEM_STORE_READERS | 4 | Read connections per file |
| REQUIEM_SQLITE_CACHE_KIB | 8192 | SQLite page cache per connection |
| REQUIEM_SQLITE_HEAP_BYTES | 100663296 | SQLite heap for the process |
| REQUIEM_CACHE_BYTES | 256000000 | Maintenance target for cache.db |

## The image (#91)

`server/Dockerfile` builds one image with `requiem-server`, `requiem-convert`, the web with Requiem
Core, and Python only for the helper: yt-dlp, ytmusicapi and their dependencies, with FFmpeg and Deno.

- **Two commands without opening the server** (`server/src/setup.rs`). `requiem-server health`
  asks `/health` and is the image's health check. `requiem-server setup [ROOT] [--external]` makes
  the folders of an installation with their owner and Navidrome's technical key. It never replaces a
  key nor touches a folder with content, and says which folders belong to somebody else.
- **`requiem-convert --if-present`** ends well without 0.X data or once converted, so Compose runs it
  on every start. If 0.X was used after the conversion, it says so.
- **At rest** there is one process. Everything the server writes is only for its own user (`umask 077`).
- **Checked by** `tools/release/smoke.py` (the image alone, without network) and
  `tools/release/stack_smoke.py` (the Compose files: a clean installation, an update from a published
  0.X, and going back). See [Tools](../tools.md#release).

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

## Newer versions

`GET /api/updates?app=1.0.0-rc.4` answers `version`, this server's, and `app`: the same version when the app that asks
is behind it, or null. Whoever administers also gets `server`: `allowed` (`MUSIC_EXTERNAL_PROVIDERS`), `on` (their
choice, `PUT /api/updates {"on": false}`) and `latest`, a newer release or null.

GitHub is asked at most once a day, or an hour after a failure, and only when an administrator with the notice on opens
Requiem. The answer never has an address: each client builds it from the version.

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
- `createPlaylist` takes `requiemAttempt`, a UUID of the client's own: the same one within ten minutes
  answers the playlist it already made. A browser sends a request again by itself when the connection
  breaks before the answer, and Navidrome would make a second playlist.
- Covers (`getCoverArt`) keep the library's `ETag` and `Last-Modified` and answer 304 to a
  revalidation. A versioned id (`al-…_hex`) is cached privately for a year, any other for a
  week. `requiem-art-<hex>` serves a playlist cover stored by Requiem to whoever can see the
  playlist. Deleting the playlist deletes its cover.
- `requiemArtists` and `requiemArtist` give each performer of a song their own page, also on somebody
  else's album. 0.X listed album artists only. A performer is who the song shows, in its artist or
  as a guest in its title: downloads may also list who wrote it, and they get no page. Each one is
  listed with `songCount`, and with `guest` when they have no album and are not the first performer
  of any song (#95). The clients show the two groups apart, and a search finds both.
  **Joint names** (#97). An album artist such as «A & B» (also «y», «and», «x» and commas) is its
  people when a song of theirs credits each one apart and the whole name is nobody's: no song is
  signed with it, and YouTube Music credits no artist with a page under it (`video_artists`). A duo
  stays one, also on a song that credits its two members, and so does a name in doubt. «feat.»,
  «ft.» and «featuring» always separate. The joint album counts for each of them and is on their
  pages. The joint name leaves the list, but its id still opens its page, for older links. This is
  only how the library is read: no file is changed.
  A library with no songs yet has an empty list. Navidrome refuses `getArtists` there with code 70,
  which 0.X and 1.0.0-rc.1 passed on as an error.
  The index is built once per account, kept 60 s for at most four accounts and never above
  10,000 songs.
- **Artist photos** (#51, `library::photos`). An artist with a picture in Navidrome keeps it. For
  the rest, the two verbs give in `coverArt` the photo known for the artist
  (`requiem-photo-<hex>`), and the page adds `photoCredit` (`source` and `page`, with author and
  licence when it is a free photo), which the clients show. Requiem keeps each photo as two JPEGs,
  of 500 and 256 pixels, in `cache.db`.
  - **First, YouTube Music** (`photos::youtube`): the photo of the artist's own page.
    - **By the song's video.** `song_videos` says which video each saved song came from, and
      `video_artists` who YouTube Music credits on it, each with their channel. Downloads and
      imports keep both. For an older song the credits are asked for by its video id. The channel
      is the one credited under this artist's name, so in a collaboration each performer gets their
      own photo and never another's.
    - **By name**, when no video tells: a song with that name and one of the person's titles, or an
      artist's page with that name that has one of those titles. Two that fit are none.
    - **The page's name** may be another («TOTE KING» for «ToteKing») when the page is the one
      credited on a song this person has. One found by searching must have the very name.
    - **Not an artist:** the channel of a label or of a person, and the names that stand for many
      («Various Artists», «Varios Artistas»…), which are never looked up.
    - Songs with a guest in the title («Luz (feat. Mar)») credit only the main artist on YouTube
      Music. The guest is looked for by name.
  - **Whoever was only listened to** has the photo of the page their songs credit: see
    [Listening history](#listening-history-80).
  - **Then Wikimedia Commons** (`photos::commons`), for whoever YouTube Music has no photo of: the
    MusicBrainz id the files carry, or a MusicBrainz artist with that name and one of the titles
    this person has; then the photo of their Wikidata item, only with a free licence.
  - **Not clear in either:** the default picture. A name alone gives no photo.
  - **When:** behind, and nothing waits for it. One visit to the list asks for everybody it lacks,
    the ones with more songs first (#95). At most 3,000 artists wait at a time, as many as photos
    are kept; accounts take turns, and an open page or somebody's statistics go before any list.
    YouTube Music goes first and answers for up to 15 artists at once: about 25 photos a minute in
    a real library. Wikimedia takes about 10 s for each artist.
  - **As they come:** an open page asks again with `requiemArtistPhoto?key=…` for a while. A list
    with photos on their way carries `photosSince`, and `requiemArtistPhotos?since=…` answers with
    the ones found after that (`found`, covers by artist id), the next `mark` and whether more are
    `pending`. It does not read the library again.
  - **After a restart** the next visit goes on with whoever is left. What YouTube Music answered is
    kept, also that it has no photo while Wikimedia is still to be asked.
  - **Failures teach nothing.** «YouTube Music did not answer» is never kept as «no photo»: a
    Wikimedia photo found meanwhile stays 6 hours. Two failures in a row stop asking that source for
    15 minutes. Then whoever has no photo yet is looked for again, without another visit. An artist
    that fails three times, or everybody after four rests in a row, waits for the next visit. A
    video that is gone is not a failure.
  - **Switches:** no photo is asked for or served with a person's providers, or the installation's,
    switched off. An empty `MUSIC_YOUTUBE_CAPABILITIES` leaves YouTube Music out; MusicBrainz,
    Wikidata or Wikimedia Commons switched off leave Wikimedia out. Only the server contacts them.
  - **Chosen by the person** (#95, `photos::chosen`): `PUT /api/artist-photos/{artist id}` takes the
    address of an artist's page on YouTube Music (`{"link": …}`) or an image (JPEG, PNG or WebP, at
    most 8 MiB and 24 megapixels), and `DELETE` takes it back. It is of that account only, for an
    artist of its library, and goes before any other photo, also Navidrome's; the page then says
    `photoChosen`. Requiem keeps the image itself with the account's data, by the artist's name, so
    it needs no provider afterwards. A page that is not an artist's, or has no photo, is refused
    with 422; YouTube Music switched off, with 409; not answering, with 503.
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

`tools/lab/library_lab.py` runs these routes against a real Navidrome 0.66.0 container and the
built server in managed mode. Everything is temporary and on loopback. It sets up two accounts,
saves from an authorised loopback source, and checks isolation, sharing, 423, removal,
covers with their validators, the performer index, the scan and revocation. The server runs
under `strace -e trace=connect` with `MUSIC_EXTERNAL_PROVIDERS=off`, and the run fails if it connects to
anything but the configured Navidrome and source.

### Navidrome 0.66.0

`compose.yaml` pins it by digest. What changed from 0.64.2 and matters here:

- **Folders are only for administrators.** A person's own account is not told where its library is any more. The sign-in
  checks that the library is in that person's folder, so the server asks with the technical account when it is left out,
  and refuses as before when it is another one. An older server answers 403 to everybody.
- **Dates are in UTC, in milliseconds.** The first start converts the database, and the old version cannot read it: it
  starts, `/ping` answers, and every sign-in fails.
- **An album was added when its songs came**, not when their files were made. A song that somebody shares is a link to an
  older file, and now comes first for who receives it. `RecentlyAddedBy` stays at its default, `scan`.
- **Lists of size 0 are empty** and `getTopSongs` stops at 500. Nothing here asks for more.
- **New libraries group albums without the release date.** The ones that exist keep their way, and their ids.

`tools/lab/navidrome_update_lab.py FROM TO [ZONE]` updates a stack where two people share songs and compares ids, lists,
favourites, ratings, plays and dates after the update, a quick scan and a full one, and after going back with the copy.
Run from 0.64.2 to 0.66.0 in UTC and in Europe/Madrid, nothing was different apart from the order of recent albums.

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
  - **Every performer of a song counts**, each with the whole play. The totals count the play once,
    and songs and albums stay with the main artist. 0.X counted the first name of the credit.
    - A song of YouTube Music has the performers its video credits (`video_artists`), which also
      say where a name ends: «Tyler, The Creator» is one. A list with nobody of the credit, such as
      the one of a video somebody else uploaded, is not used.
    - A song of the library has the artists whose pages list it.
    - Otherwise it counts for the first performer of the credit, as in 0.X.
    - With the same time, whoever was the main artist for longer goes first, and then by name.
  - **An artist heard on YouTube Music** comes with `channelId` and `coverArt`: the photo of the very
    page their songs credit, for the first 40 (`library::listened`). A name is never looked for, so
    whoever has no page of their own has no photo. Clients show the library's picture first.
  - `pending: true` says that performers or photos are being looked for, and the clients read the
    summary again for a while. Each visit asks about up to 45 videos, the most played first, in the
    queue of the artist photos and with its switches and rests. A video is asked about once; one that
    credits nobody, again after 14 days. A play itself asks nothing.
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
  | week | 165 KB | 134 ms | 2.3 ms | 3.6 / 6.7 MB |
  | month | 618 KB | 156 ms | 10.5 ms | 5.4 / 8.4 MB |
  | year | 3.2 MB | 464 ms | 126 ms | 16.8 / 17.1 MB |
  | always | 3.9 MB | 1,065 ms | 331 ms | 19.9 / 19.3 MB |

  1.0's growth includes the serialised answer and 0.X's does not. Each distinct report is held
  once, whatever the number of rankings and recent plays that show it. In this history no video is
  known and no credit names several artists. When one of the library's does, the library is asked
  who they are and the plays are counted a second time.
- Declared differences:
  - Every performer counts, and not only the first one.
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
  - Each playlist belongs to one account, unless it is shared. Every write names the revision it read: a stale one
    answers 409 and changes nothing.
  - Name, revision and entries change in one transaction. Of two editors saving the same
    revision, one wins and the other is told to reload.
  - Entries keep their id, order and repetitions, and the track as this account reported it.
    Two performers with the same name stay apart.
  - An account holds at most 200 playlists, and a playlist at most 500 entries.
  - The list answers summaries: the first four entries name the artwork mosaic.
  - `export-navidrome` creates a Navidrome copy of the library songs and counts the rest as
    omitted.
- **Shared playlists.** A mixed playlist can belong to several people (`playlist_members`), all with the same rights.
  - `GET /api/people` names the other active accounts with a managed library. It is empty where Requiem does not manage
    the libraries.
  - `POST /api/mixed-playlists/{key}/members` with `{"name"}` adds one of them; asking twice changes nothing.
  - `POST /api/playlists/{id}/share` with `{"name"}` turns a Navidrome playlist into a shared one, cover included.
    Navidrome's is deleted last. It answers 409 while an import is filling the playlist.
  - `DELETE` leaves a shared playlist whatever revision was read, and deletes it with the last person. Clients that
    do not know about sharing therefore cannot delete it for the others.
  - Summaries and details name the others in `members`. A private playlist answers exactly as before.
  - **Songs.** Navidrome gives a song one id per library. An entry keeps the id of whoever added it, and each person
    reads and writes their own (`shared_songs`). `library/shared.rs` finds the file through the technical
    administrator, links it into each library that lacks it and scans; it is found again by device and inode, never by
    tags alone. A song is linked only if the person who added it to that playlist has it (`playlist_claims`): it is in
    their library, says Navidrome, or was given to them before. Naming the id of a song shared elsewhere gives nothing.
  - **Imports.** Sharing the playlist of an import moves its `playlist_ref` to the shared one. Later choices are
    inserted there after the song they follow in the source, without undoing anybody's changes.
  - An entry not yet in the reader's library has `pending: true`. Reading such a playlist resumes the work, at most
    once a minute after a failure.
- `POST /api/playlists/{id}/edit` replaces the songs of one's own Navidrome playlist.
  - The edit compares the songs the client last saw. A retry of an edit already applied
    answers as done, and a stale one answers 409.
  - Removing every song goes by position, because Navidrome reads a missing `songId` as "keep".
  - The app's `preview|` and `external|` ids are refused (422), as 0.X did. Navidrome would
    drop them without saying so.
- `GET /api/playlists/membership` and `PUT /api/playlists/{id}/membership` say and change which
  of one's own Navidrome playlists hold a song.
  - With `mixed=true` the mixed playlists that hold it count too and come in `mixed`; the answer is 0.X's without it.
    They change through their own route.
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
  permissions first. Each account has at most 2 operations running in each lane, so one
  person's import does not hold back another's playback.
- **Queue.** Two lanes. Short operations (searches, pages, stream resolution): at most 3
  run. Downloads, which take seconds to minutes: at most 3, in their own lane, so a person's
  downloads never make their searches or playback wait. At most 64 wait (beyond that: busy,
  retryable). In each lane playback goes first, then browsing, prefetching and imports. A
  deadline answers `timedOut` and cancels the operation in the helper; so does a caller that
  goes away.
  - **Why lanes** (#85, measured in the lab with a real 12-song list): with one lane, an
    import's two downloads held both of the person's places, and its searches waited behind
    them. Searching took 9 to 32 s in all, against 6 to 12 s in 0.X; with the lanes, 5 to 6 s.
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
- **Stream locations** stay in Rust, as 0.X kept them: until 10 minutes before the provider's
  expiry, at least a minute and at most 3 hours, and 30 minutes when no expiry is stated (500
  at most). Concurrent requests for one video share one resolution. They are served after the
  helper has stopped.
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

## Search, artists and albums (#82)

`/api/search`, `/api/search/artists`, `/api/artist/{channel_id}`,
`/api/artist/{channel_id}/songs` and `/api/album/{browse_id}` are served by Rust. The answers come
from the helper's ytmusicapi operations (and yt-dlp for `source: youtube`).

- **Same answers as 0.X.** The helper keeps 0.X's normalisation:
  - artists joined by commas;
  - the largest thumbnail;
  - videos when no song matches;
  - the full album list of an artist.

  `server/helper/test_helper_parity.py` runs 0.X's `ytdlp_service` and the helper on the same
  ytmusicapi data, and their answers are equal:
  - songs, including the fallback to videos;
  - artists, filtered and unfiltered;
  - artist pages, with and without a song playlist, and with a release list that fails;
  - albums;
  - a provider failure.

  The middleware CI runs it.
- **Kept searches.** As in 0.X, a session's search is kept for 2 minutes (128 entries; empty
  answers are not kept). Identical searches in flight share one provider call. Another session
  never reads them.
- **Never in the way of audio.** Searches and pages queue in the helper behind playback and ahead
  of prefetching and imports. A search whose caller went away (a person typing on) is cancelled
  in the helper before its next provider request.
- **Checks.** The session is checked first, then the body: limits as in 0.X, 422. Ids must be
  plain YouTube Music ids (letters, digits, `-`, `_`), or the answer is 404.
- **Differences from 0.X**, intentional:
  - **Typed failures.** 0.X answered a provider failure with a bare 500. 1.0 answers 503
    `networkUnavailable` when retrying can help (the provider unreachable, the helper busy or
    restarting), 504 when the 14 s deadline passed, and 502 otherwise.
  - **Numbers are numbers.** pydantic accepted `"limit": "10"` as text; 1.0 answers 422. The
    web and Android send numbers.
  - **Local mode.** When YouTube is off (`MUSIC_YOUTUBE_CAPABILITIES` empty), nothing reaches
    the provider and Python is not started. Searches answer empty lists; artist and album pages
    answer 403 `sourceUnavailable`. 0.X searched YouTube Music even then.
- **One client per worker.** The helper keeps one ytmusicapi client per worker thread, so its
  HTTPS connection is reused. A new client per call, as in 0.X, doubled the time of a warm
  search: 830 ms against 390 ms (median of 5).
- **Measured through the supervisor** on 21-12-2026 (`helper::tests::measure_search`,
  ytmusicapi 1.12.3, real YouTube Music):

  | Measure | Value |
  | --- | --- |
  | First result with the helper stopped (Python start included) | 1071 ms |
  | Warm searches, 5 queries | 361–442 ms, median 390 ms |
  | Next search after a dropped one | 819 ms (on another worker, with a new connection) |
  | Helper memory after searching | 40 MB |
  | Helper starts | 1 |

### Choosing the YouTube Music client

Rust clients for YouTube Music were compared on 21-12-2026 with ytmusicapi, the reference.

- The same 17 searches were run with ytmusicapi twice, then with
  [ytmapi-rs](https://github.com/nick42d/youtui) 0.4.0, unauthenticated:
  - songs in Spanish, English, French, Japanese and instrumental;
  - a live version;
  - nonsense;
  - videos;
  - artists with homonyms.
- Then 4 artist pages, 8 albums and 2 ids that do not exist.
- The comparison program lived outside the repository. Its numbers are below.

Search results (first 10 songs, first 3 artists):

| Comparison | Same first result | Results in common |
| --- | --- | --- |
| ytmusicapi with itself, a minute apart | 16 of 17 | songs 5–10 of 10; artists 1–3 of 3 |
| ytmusicapi with ytmapi-rs | 16 of 16 that answered | songs 8–10 of 10; videos 5 of 10; artists 1–3 of 3 |

The two libraries differ about as much as YouTube Music differs from itself between two calls.
Times were alike after the first search: 300–750 ms with ytmusicapi, 310–650 ms with ytmapi-rs.

Artist pages and albums:

- **Albums: equal.** 8 of 8 albums had the same tracks and year.
- **Artist pages: top songs equal.** The 4 pages had the same top songs. Album previews shared
  6–10 of 10 (5 of 5 for an artist with five).
- **Singles: missing.** ytmapi-rs returned no singles for any of the 4 artists, while
  ytmusicapi returned 10 each. 0.X shows them on the artist page.

Failures:

- **No consent cookie.** From Spain, ytmapi-rs 0.4.0 could not start: music.youtube.com answers
  with the EU consent page unless a consent cookie is sent, and it sends none. It worked with its
  own reqwest client carrying `SOCS=CAI`. Not reported upstream when checked.
- **Empty artist search.** An artist search with no results failed in ytmapi-rs ("Expected
  /contents/…"); ytmusicapi answered an empty list.
- **Unknown ids.** Both failed on an unknown artist or album id, with a parse error.

Other crates:

| Crate | Last release | Licence | Why not |
| --- | --- | --- | --- |
| rustypipe 0.11.4 | 23-04-2025 | GPL-3.0 (compatible) | No release for 20 months: not reliable maintenance. Not run. |
| rusty_ytdl 0.7.4 | 10-08-2024 | MIT/Apache | Video download, no YouTube Music pages. |
| youtube_music 2.3.0 | 17-08-2024 | MIT/Apache | Inactive (25 recent downloads). |
| ytmusicapi (Rust) 0.5.0 | 05-07-2026 | MIT | Small and young (1655 downloads). |

**Decision: keep ytmusicapi in the helper.**
- ytmapi-rs is active and MIT. It matches on songs, artists and albums.
- But it misses singles, fails on an empty artist search, and needs a consent workaround in the
  EU. Moving would mean carrying patches for an essential operation.
- Re-evaluate it when those are fixed: the same queries and this table, with the Python start it
  would save (1 s on a cold search).
- yt-dlp stays for audio either way.

## Audio (#83)

### Library songs

`GET /api/stream/{track_id}` and `POST /api/stream/preparar` are served by Rust.

- **Same answers as 0.X.** The `stream` scenario in tests/reference compares every step with
  0.X:
  - status, headers and the bytes' hash;
  - the Navidrome calls, in order.

  It covers a whole song, ranges (open, suffix, beyond the end, malformed, two ranges), another
  account's song, a shared recording, an offline download, the retired variant, no session, and
  Navidrome down. The only difference is declared: `Retry-After: 1` on a retryable 503.
- **One range.** One byte range is checked before anything else (416 with 0.X's text). The
  access check (`getSong`, 3 s) comes before the first byte.
- **Variants** (`X-Requiem-Variante`). A variant is always the same bytes for a song: one that
  cannot be made this time answers 503, never other bytes under its name.
  - `original`: the library's file, with the range relayed as asked.
  - `ligera`: the file without the cover embedded in its MP4 header. The header is rebuilt in
    memory, without the `covr` items and with the chunk offsets shifted. The audio after it
    comes from the original, from the mapped range.
    - Rebuilt headers are kept by (song, size) up to 48 MiB.
    - A song with nothing to remove is its own light copy, named `original`.
    - On three M4A files made with ffmpeg, the rebuilt header was byte for byte 0.X's
      (`light_of_files`).
  - `ahorro`: Opus at 64 kbit/s in MP4, with its index first, made by ffmpeg with 0.X's options
    and repeatable byte for byte.
    - Made when first asked (a request waits for it up to 15 s), or ahead with `preparar` at a
      lower priority.
    - Kept in `cache/ahorro` in the data directory, as in 0.X: 500 MB at most, four days
      without use, never below 2 GB of free disk. The hourly maintenance sweeps them.
  - `baja` is retired: always 503.
- **Pacing.** 0.X's three steps:
  - the first piece at once;
  - the header and some audio quickly, in 16 KiB pieces;
  - the rest at a steady rate taken from the app's measure of its path.

  On mobile data, at most 30 s ahead of playback. Offline downloads are not paced.
  `rates()` and the time of every piece equal 0.X's own numbers (`fixtures/pacing-0x.json`, on a
  whole song, on mobile data, and on a song resumed from the middle of its header).
- **Revocation.** An open response checks the session every half second and the library's
  permission every 5 s.
  - It ends with an error, never a clean end, when either is gone. So a revoked transfer never
    looks like a complete offline download.
  - A check that cannot be answered is tolerated for 5 s (session) or 20 s (library).
  - Measured in the tests: signing out ended a paced response within 1.5 s, a song withdrawn
    from the library within 6 s.
- **Its own connections.** Library audio has its own pool of 24 connections, so a song paced
  over minutes never holds one of the eight that covers and lists wait for.
- **One log line per request**, `requiem.playback`, also for the ones that end in an error. Without
  accounts, sessions, addresses or media identifiers (`media` is a short hash).
  - `id` is in the answer too (`X-Requiem-Id`), so a line of the server and one of the proxy in front
    of it can be told to be the same request.
  - `status`, `range`, bytes `sent` of those announced, first byte, seconds, variant and rates.
  - `attempt`: which try of the same song it is, when the app says it (`X-Requiem-Intento`).
  - `cause` and `cache`, for external songs: why it cannot be had, and what was already known of it.
    `copy` and `location` are hits, `miss` asked the provider, `shared` waited for somebody else's
    question, `gone` and `paused` were answered without asking.
  - `outcome`: `complete`, `client-closed`, `unavailable`, `provider-limited`, `provider-error`,
    `timeout`, `busy`, `bad-range`, `denied`, `invalid`, `not-now` (the library), `stopping`,
    `internal` or `aborted:` and its reason.
  - `complete` means that every byte announced was handed to the connection. Behind a proxy that is
    the proxy, not the listener: nothing here says that the song was heard.

### External songs

`GET /api/preview/{video_id}`, `POST /api/preview/{video_id}/prepare` and
`GET /api/external/{source_id}` are served by Rust.

- **Locations.** A YouTube song's location comes from the helper (#81) and is kept by Rust.
  - Concurrent requests for one video share one resolution, across accounts.
  - The song plays after Python stops. Measured in the tests: with the helper stopped, a kept
    location played and no helper started.
  - Only `https` on `*.googlevideo.com`, port 443, without user information, and with only
    the client's `User-Agent`, `Accept` and `Accept-Language`. Anything else answers 502.
  - The provider's own redirects between its media servers are followed, at most three, with
    the same checks, and the new location is kept. A location the provider refuses is
    forgotten, and another one is resolved for the same request.
- **A song that cannot be had says why**, so that an app knows whether to ask again. Until
  1.0.0-rc.3 everything was a 502, which the Android app took for a passing failure.

  | Status | Cause | Remembered |
  | --- | --- | --- |
  | 410 | `unavailable`: removed, private, age, country, members only | 10 minutes |
  | 503 and `Retry-After` | `limited`: YouTube limits requests, or asks for a captcha or a sign-in to prove that nobody is a robot | 60 s without extractions |
  | 503 | `temporary`: the network, a 5xx, a refused location, or the helper died | no |
  | 504 | `timeout`: 15 s without starting to answer | no |
  | 502 | `unknown`: nobody has a name for it, or the answer is not valid | 1 minute |
  | 429 | `busy`: too many wait to be resolved | no |

  - The helper decides from yt-dlp's message (`describe`), and looks for a limit first: YouTube says
    «Video unavailable» then as well.
  - During a limit, what is already resolved or copied goes on playing, a song known to be gone is
    still 410, and downloads wait. `Retry-After` is what is left of the minute.
  - Whoever asks for a song while it is being resolved gets the same answer, also a passing
    failure. The next one asks again.
  - A new kind of failure leaves the start of yt-dlp's message in the log, in plain words only: no
    addresses, paths, cookies or ids.
  - Measured with `tools/lab/playback_failures_lab.py`, which asks as the app does, over HTTP: a
    removed song cost 16 requests in 29.5 s with 1.0.0-rc.3 and costs one; a network failure, 16
    requests and 16 extractions in 34 s, and now four in 9 s.
  - **A location that stops halfway.** YouTube refuses some locations with 403 as soon as a range
    goes past the first megabyte, while a one-byte probe is answered: 16 of 59 locations of two
    songs on 23-12-2026. A refused location never recovered (asked again 2 and 6 seconds later).
    It goes with the session of yt-dlp that asked: of 8 sessions with 8 locations each, on
    24-12-2026, 6 had all of them answered and 2 all refused. So the copy goes on from another
    location, asked for in another session, at the first missing byte, at most three times for one
    song, and only when the new file has the very same size. The refused session is not used again.
    Until 1.0.0-rc.1 it was, and a song could fail for as long as the helper kept it. Not measured
    with a cookies file (`YTDLP_COOKIES_FILE`), which a new session reads again. The same applies
    to a range that is redirected to another server after the probe.
- **Ranges of 2 MiB.** The provider throttles one unranged request to about real time, so
  audio is always fetched in ranges. Each range must come back exactly as asked.
- **The account's own copy.** The whole song is fetched once, then every range, seek and replay
  comes from the server, without the provider ([copies](#copies-of-external-songs-84)).
  - A range that fails (a dropped connection, 5xx, 429) is asked for again from the first
    missing byte, three times at most. A refused one is not asked for again there.
- **Preparing the next song** resolves its location and fetches the account's copy. Not a listen.
  One at a time per person, twelve a minute, sixteen in all; a refusal is
  `skipped`, never an error. `unavailable` is a song already known to be impossible.
- **Revocation** as for library songs (session every half second), without the library check.
- **Covered by** `stream::external_tests`, with a local media server standing in for the
  provider's:
  - a whole song in two ranges, a seek from memory, 416;
  - playing after Python stopped; signing out;
  - an origin refused, a redirect, a stale location, a source without ranges;
  - locations refused past their first bytes, a range sent to another server, and giving up;
  - a dropped range asked again;
  - preparing the next song;
  - authorised sources, kept and not kept.
- **Locations in batches.** Measured on 21-12-2026 with yt-dlp 2026.10.26
  (`helper::tests::measure_batches`).
  - Setup: the helper already started; batches of 1, 3, 5 and 10 real videos; the first at
    playback priority and the rest behind it; each batch with videos no earlier batch resolved.
  - Two sets of videos, each with one and with three extractors. Times are until the whole batch
    was resolved, in ms:

  | Batch | One extractor (0.X) | Three extractors |
  | --- | --- | --- |
  | 1 | 1313 / 2946 | 1433 / 1397 |
  | 3 | 2819 / 2692 | 1555 / 1340 |
  | 5 | 5897 / 4787 | 2586 / 2116 |
  | 10 | 9152 / 9988 | 3632 / 5185 |

  - **The first location** was ready in 0.86–1.4 s whatever the batch, in all but two runs
    (2.2 s and 2.9 s). Priority keeps the song someone chose ahead of the ones being prepared.
  - **0.X resolved one song at a time.** It kept one extractor behind a lock. The helper keeps
    one per worker (three), because yt-dlp is not safe across threads. A batch of three then
    takes about as long as one song.
  - **Cost:** the helper's peak memory went from 70–73 MB to 104–110 MB while it runs. It stops
    when idle.
  - **Beyond three**, each three more songs add about a second. So preparing a few songs ahead
    is enough, and the rest can wait for demand. That pacing is the queue's (#63).
- **Differences from 0.X**, intentional:
  - **Authorised sources.** A source marked `cache` is kept like a YouTube song with that
    permission: seven days without use instead of 0.X's one day.

### Copies of external songs (#84)

`server/src/stream/cache.rs`. Each account has its own copies, in memory or on disk, never in
both. They are read only with a session of that account and the source's permission at that moment.

- **On disk only where allowed.** The administrator gives the `cache` permission to an authorised
  source, or to YouTube in `MUSIC_YOUTUBE_CAPABILITIES`. YouTube does not have it by default: its
  songs stay in memory, as in 0.X. When the permission goes, so does the file.
- **Shares.** Each side has a total and a share per account.
  - An account may use more than its share while there is room.
  - When there is none, an account within its share takes back what others borrowed, the oldest
    first, and only then the oldest of all. An account beyond its share only replaces its own.
  - Room is taken for the whole song before its first byte, so many fetches at once never pass
    the limit. A song someone is listening to never leaves.
- **Complete or nothing.** A file gets its name once it is whole and synced. Parts left by a stop,
  and files of another size, are removed at the next start.
- **Without room or disk, the song still plays.** From disk to memory, and from memory to a plain
  relay. If a write fails half-way, the open responses go on from the provider at the byte they had
  reached.
- **Signing out** removes the account's songs in memory when no other device of that person has a
  session. Files stay for the next one. Disabling an account removes everything.
  - 0.X forgot them at any sign-out, and another device in the middle of the song was left waiting.
- **Names** on disk are digests: no account, song or address.

What each budget covers:

| What | Where | Limits | Before (0.X) |
| --- | --- | --- | --- |
| External songs in memory | anonymous memory | 32 MiB, 8 per account, 20 minutes unused, songs up to 16 MiB | 160 MiB, 32 a song, six songs a person |
| External songs on disk | `cache/audio` | 2 GiB, 512 MiB per account, seven days unused | authorised HTTP sources only: 256 MiB, 16 a song, one day |
| Data-saving versions | `cache/ahorro` | 500 MB, four days unused | the same |
| Headers of light copies | anonymous memory | 48 MiB | the same |
| Navidrome's songs | not copied | the library is already on this server | the same |
| Offline songs | on the device | the app's own ([Core](core.md), #70) | the same |

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_STREAM_BUFFER_MAX_BYTES` | 33554432 | Memory for everybody's external songs; 0 turns it off. 0.X: 167772160 |
| `MUSIC_STREAM_BUFFER_ACCOUNT_BYTES` | 8388608 | Share of each account in memory. New |
| `MUSIC_CACHE_DIR` | `cache` in the data directory | Folder of the audio copies, apart from the library. With 0.X's folder, its data-saving versions are used as they are. Its other files (`*.audio`, `*.json`) can be deleted |
| `MUSIC_CACHE_MAX_BYTES` | 2147483648 | Disk for external songs; 0 turns it off. 0.X: 268435456 |
| `MUSIC_CACHE_ACCOUNT_BYTES` | 536870912 | Share of each account on disk, and the largest song. New |
| `MUSIC_CACHE_TTL_SECONDS` | 604800 | Seconds without use before a file goes. 0.X: 86400 after it was made |
| `MUSIC_CACHE_MIN_FREE_BYTES` | 2147483648 | Free disk the copies never touch: below it they are removed, the oldest first. New |
| `REQUIEM_LOW_DIR`, `REQUIEM_LOW_MAX_MB`, `REQUIEM_LOW_MAX_DAYS`, `REQUIEM_LOW_MIN_FREE_MB` | `cache/ahorro`, 500, 4, 2048 | Data-saving versions, as in 0.X |

**For administrators.** `GET /api/admin/audio-cache` gives occupation, songs in use, hits and
evictions since the start, and `DELETE` removes every copy nobody is using. Neither names songs,
people or addresses. Settings shows both to administrators.

**Measured** on 22-12-2026 with `tools/lab/audio_cache_lab.py`: three people at once, twelve songs
of 5 MB each, on the optimised build. MiB of the server's own (anonymous) memory; file pages
belong to the system, which takes them back when it needs them.

| Setting | At rest | Peak | After signing out | On disk | File pages |
| --- | --- | --- | --- | --- | --- |
| 0.X's limit (160 MiB) | 4.8 | 177.3 | 17.3 | 0 | 0 |
| 32/8 MiB, no disk | 4.8 | 48.0 | 18.0 | 0 | 0 |
| 32/8 MiB and disk | 4.8 | 14.1 | 13.3 | 180 | 180 |
| Nothing kept | 4.8 | 12.9 | 11.6 | 0 | 0 |

- With the disk, a song in the cache costs the server almost no memory of its own.
- Each song in memory is a mapping of its own. As ordinary heap blocks, the allocator kept them:
  74 MiB at the peak and 60 after signing out, with the same 32 MiB limit.

## Downloads (#85)

A YouTube video saved into the person's own library, with 0.X's routes, answers and limits:
`POST /api/download`, `GET /api/status/{job}`, `POST /api/jobs/{job}/cancel`,
`GET /api/downloads`, `DELETE /api/downloads/{job}`, `POST /api/downloads/{job}/retry`.

- **Steps.** The status goes `pending` → `downloading` → `tagging` → `scanning` → `done`, or
  ends `error` or `cancelled`, as in 0.X.
  1. The library and the source's `persist` permission are checked when the download is asked
     for, and again before fetching and before publishing.
  2. The helper's `download` operation runs yt-dlp into a private staging folder under the data
     directory. It does what 0.X did: m4a when offered, otherwise the source codec remuxed by
     ffmpeg and never re-encoded; at most 64 MiB (`MUSIC_DOWNLOAD_MAX_BYTES` can lower it) and
     180 s. The helper only fetches.
  3. Rust tags the file with `lofty`, as 0.X did with mutagen: title, artist, album (the one
     asked for, else the provider's, else `Singles`), album artist (the stated one, else the
     first performer), the performers one by one when there are several, and the thumbnail as
     the cover.
  4. The file goes once into the common store and is linked into the library (#18). A video
     another library already saved is linked without fetching it again.
  5. A targeted scan waits until Navidrome lists the new song (at most 20 s).
- **Limits.** One download per account and video; five per account and twelve in all in
  flight (429 beyond); three songs download at once. A video already in the library is refused
  unless `force`.
- **Jobs.** Each download is a `download` job plus a `downloads` row with the song as asked for
  (`track_reports`), its origin (`youtube`, `youtube_music`), its step and its file. Job ids are
  UUIDs. A job waits for its turn in memory, so a restart marks a queued or running download
  `interrupted by restart`, as 0.X did.
- **Cancellation** waits for a link in progress and never cuts one: a cancelled job leaves
  either nothing or a whole song, and the recorded intent tells a retry which.
- **Retry** replaces the record with a fresh job. It is refused while the song it saved is still
  in the library, or when Navidrome already has the song.
- **Privacy.** A job is visible to its owner only, administrators included.
- **Differences from 0.X**, intentional:
  - **File path.** `file_path` and `file` are relative to the person's library
    (`Ola Lenta/Song [id].m4a`), not the server's own absolute path. No client reads them.
  - **Reasons.** A download stopped by a permission revoked meanwhile, or by a song saved
    meanwhile, says so instead of 0.X's generic `download unavailable`.
  - **Album edition of a single.** A song YouTube Music files under its own title is tagged with
    the album that carries it, when iTunes knows exactly one: same title, whole credit and length
    within two seconds. 0.X did it only with `MUSIC_METADATA_PROXY_ENABLED`; 1.0 asks through the
    provider broker (#86), so it obeys the installation's and the person's switches. An album the
    source itself states is never changed, and a doubt or a silent store leaves the single as it was.
    iTunes joins the album's people with «&»: when the song credits them all they are written as the
    song writes them, with commas, so the album is not two in Navidrome (#97).
- **Covered by** `library::downloads_tests` with the helper's fake download, which makes a real
  AAC file and thumbnail with ffmpeg. The tests check:
  - the tags, the shared copy and privacy;
  - a refusal once Navidrome has the song;
  - the helper's reasons, retry, cancellation and limits;
  - validation and the `persist` permission.

  The `jobs` reference scenario also compares the routes with 0.X.
- **Checked by hand** on 21-12-2026:
  - The helper's real `download`, with yt-dlp 2026.10.26 and the video of the helper
    measurements, gave an AAC m4a of 3.6 MB and a WebP thumbnail in 7.8 s.
  - `tag::unit::tags_a_real_download` (ignored; `REQUIEM_TAG_SAMPLE`) tagged a copy and kept
    its 225 s of AAC. It turned the WebP into the JPEG cover.
  - A synthetic m4a tagged the same way and scanned by Navidrome 0.64.2 in the lab read as
    one album artist, two performers (from ARTISTS), the year from ORIGINALDATE, and a cover.

## Recovering lost songs (#101)

Songs of YouTube whose file is gone, downloaded again into the same place (`library/recover.rs`).

| Route | What it does |
| --- | --- |
| `GET /api/recover` | How it goes: `state` (`idle`, `running`, `paused`), `missing` and `total` of YouTube, `waiting`, `done`, `failed`, the song in hand, why it waits and until when (`wait`), why it stopped by itself (`stopped`), and the seconds each song takes (`each`) |
| `GET /api/recover/songs` | The whole list, with `earlier` for those that were missing before the rest, `without` for those that were not of YouTube, and `empty` when there is nothing in the music folder |
| `POST /api/recover` | Starts: `leave`, the videos the person does not want, and `empty`, needed with an empty folder |
| `PUT /api/recover` | `{"on": false}` stops it; `{"on": true}` goes on, also with those that failed |
| `POST /api/recover/{video}` | `{"with": video}`: another recording for one that failed, in its place |
| `DELETE /api/recover/{video}` | Gives up on one that failed |

- **What is missing** is a `publication_intents` row of YouTube without its file. Its tags are those Navidrome remembers
  (`GET /api/missing` with the technical account) or still believes (`GET /api/song`): with a whole library empty it does
  not mark anything as missing. Songs shared before 1.0.0-rc.5 have no row, and are known by the fixed part of their name.
- **The same song for Navidrome** is the same path. With another format now, the name changes its ending and Navidrome
  follows it by its tags.
- **Everybody at once.** Before any scan, the file is linked into every library that lost it, the oldest copy first.
  Navidrome takes a song missing in one library and newer in another for one that moved, and changes its owner
  (`scanner/phase_2_missing_tracks.go`, 0.66.0).
- **Pace.** One song in the whole server, with 12 to 24 s after each. A limit stops everybody 15 minutes, doubling up to
  two hours; two songs in a row without an answer, five minutes. What is already in `.store/` is linked without waiting.
- **Stops by itself** when the disk of the music changes or is full, or the session or the permission ends. A restart
  leaves it paused: going on needs the person's session.
- **Covered by** `library::recover_tests`, and `tools/lab/recover_lab.py` with a real Navidrome: everything lost, two
  people who share songs, a restart half way, a limit, a video that is gone, and the ids, stars, favourites and playlists
  of both compared.
- **Checked by hand** on 02-01-2027 with YouTube: a saved video was lost and came back with the same id, size and album.

## Playlist imports (#85)

A playlist read from Spotify or from the owner's own export, matched against the person's
library, completed from YouTube Music and written as a Navidrome playlist, with 0.X's routes,
answers and recovery: `POST /api/import/spotify`, `POST /api/import/file`, `GET /api/imports`,
`GET|DELETE /api/import/{id}`, `POST /api/import/{id}/decision|cancel|attach`, and
`GET /api/manual-inbox`, `DELETE /api/manual-inbox/{id}`,
`POST /api/manual-inbox/{id}/upload|refresh`.

- **Sources** (`library::imports::source`):
  - **The owner's export.** A CSV with a header row (Exportify's English and Spanish column
    names) or one `Artist - Title` per line, up to 5,000 positions. The text helpers reproduce
    the Python built-ins 0.X used (`csv`, `str.strip`, `str.splitlines`, `float`), so the same
    file gives the same positions.
  - **Spotify.** The public embed page, at most 500 positions, flagged
    `embed_partial_or_unknown` when it cannot say it gave everything. With
    `MUSIC_SPOTIFY_METADATA_TOKEN_FILE` or `MUSIC_SPOTIFY_CLIENT_FILE`, the documented Web API
    instead, page by page with its snapshot checked at the end.
- **The worker**, per position, as 0.X's:
  1. The library: a strict `search3` by title, ranked with the import matcher of
     `requiem-engine`. Lookups go one at a time in position order, with at most 16 positions
     open ahead of them. Opening the whole playlist at once filled the database's queue: past
     some hundreds of positions, a choice made before could be asked again and a song could fail.
  2. YouTube Music: up to three queries through the helper until one gives a recording the
     matcher accepts on its own, or two that both qualify (the person chooses). Two searches
     run at once per import. A recording the person confirmed for the same source item in an
     earlier import is used again without searching.
  3. The audio: `downloads::publish`, the same path as a single download, with one retry after
     a transient provider failure. Two per import, inside the helper's download lane. Inside
     the helper, a media URL YouTube refuses (HTTP 403) is fetched again at once, up to twice.
  4. The playlist, while the round goes on: the first song downloaded goes in at once, then at
     most one batch every 10 s (a scan of the folders written to, the lookups, the playlist
     rewritten when it gained songs). When nothing needs a download yet, the songs the library
     already has go in after 3 s.
  5. At the end of the round, a download that still failed is tried once more, without
     searching again. Then the remaining songs are indexed, with rechecks after 3, 6, 12 and
     24 s.
  6. The playlist: created once, or rewritten in place only while it still holds what the
     import last wrote.

  A position the matcher cannot decide waits for the person (`review`, `not_found`,
  `search_failed`, `download_failed`).
- **Choices** (`decision`): `confirm` a candidate, `skip` (the song waits in the manual inbox),
  `retry`, `search` with a query, `resume`, `refresh_source` (read the source again, or the
  owner's export, without moving a position already imported) and `create_new` (only when the
  destination disappeared). A choice names the position's revision, so choices on other
  positions are accepted while the import runs; one on a position being processed is refused.
  Searches run well ahead of downloads, so the questions come in the first seconds; an answer
  joins the running round at once and its song is downloaded alongside the others (0.X took it
  only after the round's downloads and indexing).
- **The manual inbox** (`library::imports::manual`). A skipped song waits for the owner's own
  MP3 (`upload`, `audio/mpeg`, at most 64 MiB, the reference's revision in `X-Item-Revision`):
  - ffmpeg reads it only as MP3 and writes a 192 kbit/s MP3 without the upload's metadata,
    chapters or pictures, at most 96 MiB; two at a time in the server (429 with
    `Retry-After: 5` beyond, after a second's wait);
  - it is tagged with the reference's title, artist and album and an opaque marker as its only
    comment, kept in the store under its own key (never shared with another library) and linked
    into the person's library like any save, its destination recorded first;
  - a targeted scan then waits up to 8 s for exactly one song with that marker, title and
    artist: the song is the reference's `songId`, otherwise it stays `index_pending` and
    `refresh` looks again. A file already published is never received again, and a published
    file removed by hand asks for review instead of a new upload.
- **Limits.** One running import per person and three in all. A new import beyond them is refused
  (429). They bound the work and not the decisions (#49, `library::imports::wait`):
  - `confirm`, `retry`, `search` and `resume` on a stopped import with no room are saved, in one
    transaction, with the import in `status: "queued"`. `waitingFor` says why: `account`, another
    import of the person, or `server`. The client is told only once it is saved.
  - Imports start in order of arrival when there is room. One whose person still has another
    running does not hold back the rest. A batch waits in the same list before each playlist when
    anything else waits.
  - The session and the access to the library are checked again when the turn comes. If they no
    longer stand, the import stops with its choices and offers «Continuar».
  - Pausing or deleting an import takes it out of the list. The list is in memory: after a restart
    those imports read as `interrupted`, with their choices.
  - The same choice sent twice, because the answer was lost, is answered as saved. A different one
    on an old revision gets 409.
- **Recovery.** Pausing waits for a song being linked. A restart pauses a running or waiting import
  in phase `interrupted`. An unanswered creation is never repeated: `attach` names the playlist,
  which must hold exactly the imported songs.
- **Differences from 0.X**, intentional:
  - **A choice with no room** (#49). 0.X answered 429 and lost it.
  - **Acoustic comparison.** 0.X could compare audio against an operator manifest
    (`MUSIC_ACOUSTIC_MANIFEST`). No installation configured one, and 1.0 has none: every
    position reports `no_reference`, as 0.X did without a manifest. [The study](matching.md) says why.
  - **ISRC of the library** (#93). The file with the ISRC asked for is the song. 0.X left it out, and
    downloaded again a song it had twice under the same title.
  - **Indexing wait.** 0.X started a scan and slept 1.5 s. 1.0 waits until Navidrome reports
    the scan finished (at most 30 s), so fewer rechecks are needed.
  - **Timings.** Measured seconds; 0.X also timed the provider's HTTP request inside a search.
  - **Speed** (#85). 0.X wrote the playlist only at the end of the round, searched on after
    two recordings already qualified, asked again for a choice already made, waited 3 s after
    a refused media URL and gave up on it after one retry. Measured in the lab with a real
    12-song album (`tools/lab/import_bench.py`, real YouTube Music, a pinned Navidrome):
    - the first song is in the playlist after 6 to 9 s, against 37 to 71 s (the whole import)
      in 0.X;
    - 12 of 12 songs in each of the last 5 runs, against 44 of 48 in 0.X and 46 of 48 before
      these changes;
    - the whole import takes as long: 39 to 71 s against 37 to 71 s in 0.X. The two downloads
      at a time set it, and YouTube's speed varies that much between consecutive runs;
    - the server's peak memory is 75 to 97 MB, against 144 to 154 MB for 0.X.
  - **Speed of large imports** (#85). Measured on 23-12-2026 with invented songs
    (`tools/lab/import_scale.py`): both servers get the same answers after the same waits (0.12 s a
    search, 0.4 s a download), so the difference is theirs and not YouTube's. A tenth of each list
    is already in the library, a tenth is repeated, and some songs are missing, ambiguous, refused
    once or withdrawn. Medians of five runs of 100 songs and two of 500; one run of 1,800. 1.0 was
    built without link-time optimisation.

    | | 100: 0.X | 1.0 | 500: 0.X | 1.0 | 1,800: 0.X | 1.0 |
    | --- | ---: | ---: | ---: | ---: | ---: | ---: |
    | Whole import, s | 20.7 | 19.2 | 95.9 | 89.2 | 383 | 322 |
    | First song in the playlist, s | 20.6 | 2.0 | 95.8 | 2.1 | 383 | 2.1 |
    | Songs in the playlist | 76 | 84 | 385 | 420 | 1,397 | 1,512 |
    | CPU, s | 3.3 | 1.6 | 24.9 | 9.5 | 172 | 44 |
    | Peak memory of the server, MB | 101 | 26 | 110 | 38 | 141 | 75 |
    | The same with the helper, MB | 101 | 44 | 110 | 55 | 141 | 92 |
    | Written to disk, MB | 33 | 31 | 392 | 166 | 3,758 | 647 |
    | Reading the import, p50 / p95, ms | 30 / 37 | 10 / 11 | 128 / 192 | 35 / 46 | 405 / 584 | 123 / 180 |
    | A library song meanwhile, p50 / p95, ms | 52 / 71 | 40 / 45 | 54 / 81 | 42 / 46 | 52 / 85 | 61 / 66 |
    | Requests to Navidrome | 342 | 365 | 1,677 | 1,783 | 6,173 | 6,356 |
    | Databases at the end, MB | 0.7 | 5.2 | 2.2 | 6.6 | 7.4 | 11.1 |
    | Same list again: whole, s | 3.1 | 3.0 | 16.0 | 14.3 | 63.6 | 52.8 |
    | Same list again: first in the playlist, s | 3.1 | 3.0 | 16.0 | 3.1 | 63.5 | 3.1 |
    | Same list again: answers asked again | 5 of 5 | 0 | 5 of 5 | 0 | 5 of 5 | 0 |

    - The songs 0.X lacks are the repeated ones whose first copy was still downloading; a second
      import finds them. Neither server put a wrong song in a position.
    - Reading the import includes what the tool needs to read the JSON: 13 of 24 ms with 500 songs
      and the import stopped.
    - 1.0 asks Navidrome a little more, and for more scans (27 against 2 with 1,800 songs), because
      it fills the playlist while it works.
    - The image sets `MALLOC_ARENA_MAX=2`, and so did these runs. Without it the memory an answer
      frees stays in the thread that built it: 97 against 55 MB of anonymous memory during an import
      of 1,800 songs with short waits.
- **Covered by:**
  - `library::imports::source` against `server/tests/import_sources.json`, what 0.X's reader
    answered for 43 exports, embed pages, Web API tracks and links (written by
    `server/tests/import_sources.py`);
  - `library::imports::tests` with the helper's fake search and download and the fixture
    Navidrome: a full import and its completion into the same playlist, a question answered by
    a choice, an omission in the manual inbox, one import per person, a pause and «Continuar»,
    `attach`, `refresh_source`, the global limit, choices that wait for the person's other import
    and for a busy server (repeated, stale, paused, deleted, signed out, continued, and between two
    playlists of a batch), the playlist growing during the import, the library's songs in it before
    the downloads, a list longer than the database's queue, the
    later retry of a failed download, a remembered choice, a choice downloaded during the
    import, and an owner's MP3 saved, found by its marker, refreshed and refused once removed;
  - `helper::tests` (the download lane) and `server/helper/test_helper_download.py` (a refused
    media URL fetched again);
  - the `imports` reference scenario, which compares answers, refusals, Navidrome calls in
    order and the final state with 0.X, and `manual-inbox`, the refusals of an upload and a
    refresh before anything is converted or written.

## Import batches (#85)

Several playlists imported one after another, with 0.X's routes and answers:
`GET /api/import-batch` (the person's latest batch), `POST /api/import-batch/zip|spotify`,
`GET|PUT /api/import-batch/config`, `GET|DELETE /api/import-batch/{id}` and
`POST /api/import-batch/{id}/start|resume|remove|pause` (`library::imports::batch`).

- **The proposal.** One per person: a new one replaces any proposal not yet started.
  - **Exportify's «Exportar todo» archive**, at most 8 MiB: one playlist per CSV member in the
    archive's order, named after the file as Exportify writes it, read with the owner's export
    reader. Members are named as Python's `zipfile` names them (UTF-8 when flagged, CP437
    otherwise). At most 200 playlists and 64 MiB unpacked; a member over 4 MiB, or one that
    cannot be read, is listed with a note instead of tracks.
  - **The owner's Spotify sign-in.** The browser reads the playlists with the person's own
    Spotify application and sends them: at most 200 playlists of 10,000 tracks. Fields are
    read with pydantic's lax rules, as 0.X did.
  - **The application id** (`config`): 32 lowercase hex digits kept per account
    (`account_settings`), or fixed for everybody with `MUSIC_SPOTIFY_LOGIN_CLIENT_ID`. It is a
    public identifier, never a secret.
- **The queue.** `start` takes the chosen positions, optionally renamed, and imports them in
  order as ordinary imports (`GET /api/import/{id}` shows each). A playlist whose name the
  person already has is flagged `existing`. A playlist that cannot start is marked `failed`
  and the queue goes on. With another import of the person running, a refused session or the
  global limit, `start` and `resume` leave the queue paused (`busy` or `session`). Between two
  playlists it takes its turn by itself, after the choices that already waited (#49).
- **Pausing.** `pause` starts no further playlist; the import running goes on to its end and,
  if the person pauses that import, the batch stops with it. `resume` continues a paused import
  unless the person paused it or it stopped on an error a resume cannot fix.
- **Recovery.** A restart leaves the batch as it was: its paused import reads as `interrupted`
  and `resume` continues it. A batch between two playlists is paused as `interrupted`.
- **Forgetting** (`DELETE`) removes the queue only; its imports, playlists and music stay.
- **Differences from 0.X**, intentional:
  - **Request size.** Imports have their own limits instead of the server's 1 MiB:
    24 MiB for a single import, as before, 8 MiB for an archive (413 with 0.X's text) and
    32 MiB for the playlists read from Spotify, where 0.X set none.
  - **Unreadable members.** An encrypted member, one with an unsupported compression or with a
    wrong checksum is listed as `unreadable`; 0.X failed the whole request with a 500.
  - **Numbers past 64 bits.** A track number written as `1e20` is refused by pydantic but
    read as a very large integer, as the browser's own JSON would send it.
  - **Renamed duplicates.** When two names in `names` mean the same position (`"1"` and
    `"01"`), 0.X kept the last in the document; 1.0 reads keys in sorted order.
- **Covered by:**
  - `library::imports::batch` against `server/tests/import_batches.json`, what 0.X answered for
    236 Spotify bodies, starts, removals, configurations, names and archives, and its CP437
    table (written by `server/tests/import_batches.py`);
  - `library::imports::tests`: a batch importing its playlists one after another, a pause
    waiting for «Continuar», a batch waiting for another import and stopping with a paused
    import, and an archive becoming a proposal;
  - the `import-batches` reference scenario: the application id, a proposal replaced by an
    archive, refusals before and after the start, the queue, ownership and forgetting.

## Inicio's generated lists (#88)

The lists of Inicio, with 0.X's routes and answers: `GET /api/home/playlists`,
`POST /api/home/playlists/refresh`, `POST /api/home/weekly`, `GET /api/home/artists`,
`GET /api/home/playlists/{key}`, `POST /api/home/playlists/{key}/save` and
`GET|PUT /api/home/settings` (`server/src/home`). How they are chosen is in
[recommendations.md](recommendations.md#generated-lists-88). New in 1.0:

- `GET|PUT /api/home/lists`: the groups of lists in shelf order, `{"lists": [{"key", "visible"}]}`;
  `PUT` takes `{"hidden": [...]}`. A hidden group is neither built nor listed.
- `GET|PUT /api/home/welcome`: the optional welcome of a new account and what «Personalizar Inicio»
  edits later: `pending`, `artists` (`name`, `channelId`), `genres`, `available`, `profile`
  (`familiar`, `balanced`, `discovery`), `external` (the person's provider switch) and
  `externalAvailable` (the installation's). Every field of `PUT` is optional; `{}` skips it.
- `tz`, an IANA zone, on `GET /api/home/playlists` and on `refresh`: the person's day, which
  renews the daily mix and the radar. The last one is kept; without any, the server's zone.
- `only`, a list's key, on `refresh`: rebuilds that list alone.
- `POST /api/home/radio`: a queue about `{"track": …}` or `{"artist": "name"}`, as
  `{"items": [{"id", "track", "cover"}]}`, empty when nothing fits
  ([rules](recommendations.md#radios-and-the-end-of-a-queue-63)).
- `GET|PUT /api/home/blocks`: what the account does not want suggested, `{"artists", "tracks"}`,
  newest first. `PUT` takes one `artist` or `track` and `blocked`, and answers the new state; 409
  when there is no room ([rules](recommendations.md#not-recommending-87)).

- **Updates.** One per account at a time, at most two on the server. `GET /api/home/playlists`
  starts one when it is due: once a day, or five minutes after a failure (a provider's included),
  while the weekly list waits for songs, or after a first listen. `refresh` starts one at once, at most once a minute
  (429 «Espera un minuto antes de volver a actualizar.»). The answer is the stored lists and
  `status` (`updating`, `checked`, `profile`, the weekly list's counts, `error`).
- **Every step checks the session.** An update stops when the session ends, and lists are
  written only while it is valid. A failure keeps the previous lists and says so in `error`.
- **Playable only.** A proposal becomes the account's library song first (Navidrome `search3`
  with the person's own credential), then a YouTube Music result the administrator allows to
  stream. Nothing is downloaded or written to Navidrome.
- **Saving** (`save`) writes an independent mixed playlist named «*list* · *dd/mm/yyyy*» (the
  day its songs last changed). A list without songs answers 409.
- **Settings.** `continue_similar` (on by default) is the account setting of 0.X, with the same
  strict body: one boolean read with pydantic's lax rules.
- **Continuing a finished queue** (`POST /api/home/continue`, the server's part of #63). Up to
  five songs, read-only, with 0.X's strict body (`artists` ≤ 10, `exclude` ≤ 600, `videoId`)
  and, new in 1.0, the `track` that ended:
  - they come from [the same path as a radio](recommendations.md#radios-and-the-end-of-a-queue-63),
    which asks YouTube Music only when what is stored is not enough;
  - an empty batch ends the queue;
  - `{"enabled": false}` when the person turned it off.
- **Differences from 0.X**, intentional:
  - **No Aurral.** Activating the weekly list needs no flow and cannot fail for it: 0.X answered
    409 or 502 when Aurral refused, and 424 asked to link an Aurral account.
  - **The end of a queue keeps to its context.** 0.X completed the batch with songs of any
    generated list.
  - **Two lists from the history**: «En bucle» and «Vuelve a escuchar» (`kind` `history`).
  - **Provider failures** read as the profile `unavailable`, never as a request to link an
    account.
- **Covered by:**
  - `home::tests`: an account with listens gets its mix, its artists row, its history lists
    and, once activated, its weekly list from the fake providers, the library and YouTube; a
    new account gets its first lists from the welcome; the daily mix changes with the person's
    day or when asked; hidden lists are not built; a homonym's songs stay out;
    a failing provider keeps the history list; the personal switch sends nothing; refusals
    and settings; radios of a song and of an artist; the end of a queue with and without lists;
    what a person blocks leaves their lists at once, and only theirs;
  - `live_welcome`, run by hand, makes a new account's lists with the real providers;
  - the `home-lists` reference scenario: refusals, settings and the first load and refresh of
    an account without listens; `home-continue`: refusals, the library follow-up asked of
    Navidrome and the setting turning it off.

## Release calendar (#89)

«Novedades para ti», with 0.X's routes and answers and without Deezer: `GET /api/home/releases`,
`GET /api/home/releases/{key}` and `GET /api/home/releases/{key}/cover` (`server/src/home/releases`).
Why these providers is in [providers.md](providers.md#decision-per-capability), the tables in
[storage.md](storage.md#cachedb).

- **Who is followed.** The twenty artists the account listened to most in 90 days, identified in
  MusicBrainz as in the generated lists, and up to twenty artists similar to its month's favourites.
  Without an identified MBID an artist has no calendar: a name alone never chooses one.
- **One refresh per artist and day, shared by every account** (`refresh.rs`):
  1. MusicBrainz's release groups and recordings give the reference titles and the original dates.
  2. The store profile is the exact-name one that shares most titles with them. The link is kept
     30 days. Tied profiles, or one without a shared title, show nothing and are tried again
     after a week.
  3. The profile's releases of the last and next four weeks, and its latest songs, which fix the
     day and give the tracks.
  4. The artist's YouTube Music channel, linked in the same way, when a recent release has no
     MusicBrainz group or no cover.
- **What each release is** (`rules.rs`, with the study's tests):
  - `reissue`: MusicBrainz, YouTube Music or an earlier record of the profile has the same title
    and format more than 28 days before. It keeps its original date and is not news.
  - `unconfirmed`: only the store knows it, it is credited to the artist alone, and its ℗ holder
    is in none of the artist's corroborated releases. Never shown.
  - `confirmed`: the rest.
- **What an account sees.** Its artists' confirmed releases, minus the ones already in its library.
  At most twenty: listened artists before similar ones, newest first, upcoming ones last. A
  collaboration comes once. A single whose song is on a shown album or EP is left out.
- **When.** `GET /api/home/releases` starts the account's pass once a day, or after its first
  listen, and says `preparing` meanwhile. Releases appear as each artist is ready. Artists are
  refreshed one at a time on the whole server, and accounts take turns.
- **A provider that fails** keeps what was known: an older answer is used, or the stored releases
  stay. The artist is asked again in an hour, a wait that doubles up to a day.
- **Songs of a release.** The library first, then the release's own YouTube Music page, then a
  search. Found in the background and kept in memory for a day (five minutes when a provider
  failed). A person may have two in preparation (429); a future release answers 409.
- **Covers** come from Cover Art Archive or YouTube Music, through the server, as a JPEG of at most
  640 px that the client may keep for a day. A redirect is followed only to their hosts.
- **Settings.** `MUSIC_STOREFRONT` is the store country (`ES`): catalogues and days differ between
  countries. `MUSIC_DISABLED_PROVIDERS=itunesSearch` turns the store off. With every provider off,
  for the installation or the person, nothing is asked and nothing stored is shown.
- **Differences from 0.X**, intentional:
  - `artist` is the printed credit («Natos y Waor, Recycled J»), not the followed artist alone.
  - Homonyms: 0.X took the most-followed Deezer artist with the name.
  - The answer is chosen when it is read, so a release can appear while others are prepared.
- **Known limits.** MusicBrainz is read up to 100 release groups per artist, so an old record of a
  larger catalogue may be missed as original date. Without YouTube, an artist with few releases in
  MusicBrainz has fewer corroborated holders, and more releases stay unconfirmed.
- **Covered by:** `home::releases::rules` (the study's and 0.X's cases), `home::releases::tests`
  (an account's calendar with a homonym, a reissue, a collaboration, an owned release and an
  upcoming one; sharing between accounts; songs and cover; failures and a withdrawn release; the
  switch) and the `home-releases` reference scenario. `live_calendar`, run by hand, reads the real
  providers.

## Resource ownership

On Unix the server locks its data directory for its lifetime. Both files pass the read-only
preflight before the writer threads start. A half-done conversion, unresolved rows of one and broken
foreign keys prevent activation. Running jobs, and queued single downloads, are marked interrupted before serving (a running playlist import is paused instead, to be resumed, and an import batch keeps its state). Other queued
work stays queued. Maintenance runs at startup and once per hour, using persisted task deadlines.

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
