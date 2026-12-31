# Playback and cache

## How a song reaches the player

A library song is streamed by Requiem from the file in `/music` (`GET /api/stream/{id}`). Requiem sends the start of
the song at once and the rest at a steady pace, faster than it plays, so a slow or mobile network is not flooded
with data the listener may skip. Offline downloads are sent whole, without pacing.

A YouTube song is played without saving it: yt-dlp resolves the audio URL, and Requiem relays it in ranged
chunks (YouTube throttles single un-ranged requests to about real time) with byte-range support, so the player can
seek.

## Variants of a song

The app and the browser ask for one of three files of the same song. The app asks with the `X-Requiem-Variante`
header and keeps each one under its own key. The browser asks with `?variante=` in the address, so its own cache
keeps them apart. The server never answers one variant with another.

| Variant | What it is | When it is asked for |
| --- | --- | --- |
| `original` | The file as stored | When neither of the others applies or can be served |
| `ligera` (light) | The same MP4/M4A audio without the cover embedded in its header, rebuilt in memory; nothing on disk changes | By default. All library songs carried their cover in the header (median 456 KB), and a player cannot make a sound before it has the whole header: without it a song needs a median of 133 KB instead of 588 KB to start (measured 18-11-2026) |
| `ahorro` (data saving) | Opus 64 kbit/s in MP4, without the embedded cover, made with ffmpeg the first time it is asked for | When the listener saves data on this network, and on any bad connection whatever the choice |

**Data saving** (Settings → *Ahorro de datos*): *never*, *on mobile data* (the default) or *always*. The app and
each browser have their own. Below 200 kbit/s measured, every song asks for the data-saving copy whatever the setting; below 2 Mbit/s the app also asks
for smaller covers. The choice is made when a song starts and kept for that song: a change of network applies from
the next one.

On mobile data the player stops loading once 30 s of the song are buffered ahead, and goes on as it plays down.

Not every browser says what network it uses. In those, *on mobile data* cannot tell, and Settings says so. A browser
that cannot play Opus in MP4 asks for the light copy. If the server cannot start a copy, the player asks for the next
one before any sound: data saving, light, original.

The data-saving copies are kept on the server for later requests and removed after four days without use or
when they pass 500 MB in total (`REQUIEM_LOW_MAX_DAYS`, `REQUIEM_LOW_MAX_MB`). Nothing is converted in advance.

## Server caches

| Cache | Contents | Limits |
| --- | --- | --- |
| `runtime/cache/requiem-ahorro/` | Data-saving copies | 4 days unused / 500 MB |
| `runtime/cache/audio/` | Songs from YouTube or your own HTTP sources, for the person who played them, only when the source has the `cache` permission | 2 GiB in total and 512 MiB per account / 7 days unused |
| The server's memory | Songs from outside being played, when they cannot be on disk | 32 MiB in total and 8 MiB per account / 20 minutes unused |
| In the browser / app | Covers, sent with long-lived cache headers (versioned covers: one year) | — |

An account may use more than its share while nobody else needs the room. Songs of your own library are not copied:
they are already on this server. The administrator sees how much there is, and can empty it, in **Ajustes**. The
variables are in [Memory and disk](installation.md#memory-and-disk).

## Phone: cache, prefill and downloads

The Android app keeps three kinds of songs on the phone:

| Kind | How it gets there | How it leaves |
| --- | --- | --- |
| **Song cache** | Everything played is kept as it streams, up to the cache size set in Settings (4 GB by default) | Least recently used first, when the cache is full |
| **Wi-Fi prefill** (*Guardar con Wi-Fi lo que más escuchas*) | Every 6 hours, on Wi-Fi or another unmetered network and with battery, the app fills up to **40 %** of the cache with: the weekly list, then your favourites, then your most played songs (by play count), for up to 8 minutes per run | Like the rest of the cache |
| **Downloads** (*Descargar en el teléfono*) | A song, album or playlist you choose to keep offline | Only when you remove it; never evicted |

The app also fetches the start of the next songs in the queue ahead of time, so a skip starts at once.

Offline, the library opens with what the phone keeps: playlists show their last known order, and **Inicio → En el
teléfono** lists everything playable without connection.

### How a download goes

Downloads need Wi-Fi or another unmetered network. The button of the playlist or album, the list of downloads and the
mark of each song always say how it goes: waiting for Wi-Fi or for a connection, downloading (3 of 12), some songs not
downloaded, or on the phone. A song counts as downloaded only when all its bytes are there.

- A failed song is asked for again when Wi-Fi comes back, when the app opens and when you tap the warning. What is
  already on the phone is not downloaded again.
- With the app closed, the job that runs every few hours on Wi-Fi first finishes the downloads left half done.
- A downloaded playlist follows the playlist: new songs come down and removed ones leave the phone.
- A song from outside the library that does not allow a copy is left out, and the app says how many were.

### Changing playlists offline

On the phone you can create, rename, reorder and delete playlists, add and remove songs, and mark favourites without
a connection, or while the server does not answer. The changes stay on the phone, also if the app is closed, and are
sent when the server answers. Until then the playlist says so.

If the playlist also changed elsewhere, both changes stay: what you removed goes, what you added comes in, and what
others did is kept. Changes to a playlist that no longer exists cannot be saved, and the app tells you. Sharing,
importing, exporting and changing covers need the server.

## Listens

A listen counts when you played at least half of the song or 4 minutes, whichever is less; songs shorter than 30 s
never count. The app and the web keep each listen in a durable queue until Requiem saves it in the user's history,
also when the phone was offline at the time. See [recommendations.md](recommendations.md).
