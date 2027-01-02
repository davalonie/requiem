# Installation

Requiem runs as a Compose stack: Requiem (web app and API) and Navidrome (the music library). Only Requiem's port is
published; Navidrome lives on a private Docker network. You need Linux with Docker Engine and Compose v2. You do not
need to clone this repository, build images or install Python.

**Tested architecture:** `linux/amd64`. `linux/arm64` (Raspberry Pi, ARM NAS) has not been validated yet; it will
be announced here once the whole stack has been checked on it.

| What you want | Go to |
| --- | --- |
| A new installation | [Install](#1-install) |
| You already have a 0.X | [Updating from 0.X](#from-0x-to-10) |
| You already have a Navidrome and only want Requiem in front of it | [Your own Navidrome](#your-own-navidrome) |

**1.0.0-rc.5 is a release candidate**, to try: 1.0 is not finished. The stable version is 0.9.1, with
[its own guide](https://github.com/davalonie/requiem/blob/v0.9.1/docs/installation.md). If you
already use 0.9.1, copy its data before trying this one, as [Updating from 0.X](#from-0x-to-10) says.

## 1. Install

Download the files of the version you install into an empty folder and start it:

```sh
mkdir requiem && cd requiem
V=1.0.0-rc.5   # the version you install
curl -fLO "https://github.com/davalonie/requiem/releases/download/v$V/compose.yaml"
docker compose up -d --wait
```

Open `http://localhost:8000`. A new install shows **Crear cuenta de administrador**: choose a user name and a
password and press **Crear cuenta**. That account gets its own private library, and it may add other people from
**Más → Ajustes y cuenta → Cuentas** (see [access.md](access.md#accounts)).

**Create the administrator before publishing the server.** Until it exists, the first person who reaches the
install can create it. Once it exists every other browser or phone sees the usual sign-in, also after a restart. If
a service fails during the setup, press **Crear cuenta** again with the same name and password: it completes the
same account.

`compose.yaml` works without a `.env` file and without preparing any key by hand. Add your music to your library
folder (`runtime/music/<your id>/`, or the folder of `MUSIC_DIR`) or download it from the app. The paths below use
the default `runtime/`; with `MUSIC_RUNTIME_DIR` they are under that folder.

## 2. Choose the options

All options go in a `.env` file next to `compose.yaml` and are optional. Run `docker compose up -d --wait` after
changing it. An empty value counts as not set.

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_PUBLIC_ORIGIN` | empty | The HTTPS origin people open, for example `https://musica.ejemplo.es` (needed for the Android app) |
| `MUSIC_BIND`, `MUSIC_PORT` | `127.0.0.1`, `8000` | Interface and port where Requiem listens on the host |
| `MUSIC_RUNTIME_DIR` | `./runtime` | Folder for the data, keys, databases and cache, for example on another disk. Set it before the first start |
| `MUSIC_DIR` | `$MUSIC_RUNTIME_DIR/music` | Folder with the music on the host: each song once in `.store/`, and a subfolder per account linking its songs. Keep it on one filesystem (hard links) |
| `MUSIC_UID`, `MUSIC_GID` | `1000` | Owner of the files the containers write (`id -u`, `id -g`) |
| `COMPOSE_FILE` | `compose.yaml` | Files to use, separated by `:` (see [Variants](#3-variants)) |
| `MUSIC_COOKIE_SECURE` | `true` | Set `false` only to try it over plain HTTP from another machine |
| `MUSIC_IMAGE` | the published image of the version | Another Requiem image (`compose.dev.yaml` uses `requiem:local`) |

A typical homelab `.env`:

```sh
MUSIC_PUBLIC_ORIGIN=https://musica.ejemplo.es
MUSIC_DIR=/mnt/musica
MUSIC_UID=1000
MUSIC_GID=1000
```

### Music from outside your library

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_YOUTUBE_CAPABILITIES` | empty (YouTube off) | Any of `stream,offline,persist,cache`; see [library.md](library.md#youtube-permissions). `cache` lets the server keep the songs people play on its disk |
| `MUSIC_EXTERNAL_PROVIDERS` | `on` | `off` sends nothing to the metadata providers: recommendations come only from your library and history, there is no release calendar, and nobody is told of newer versions of Requiem |
| `MUSIC_DISABLED_PROVIDERS` | empty | Providers to leave out, separated by commas: `musicBrainz`, `listenBrainz`, `listenBrainzLabs`, `coverArtArchive`, `wikidata`, `wikimediaCommons`, `itunesSearch` |
| `MUSIC_STOREFRONT` | `ES` | Two letters: the store country of the release calendar |
| `MUSIC_GENERATED_PLAYLIST_SIZE` | `30` | Songs per generated list, 10–50; see [recommendations.md](recommendations.md) |
| `MUSIC_SPOTIFY_LOGIN_CLIENT_ID` | empty | One Spotify application for everybody who imports playlists; without it each person uses their own |

No provider needs a key. What they receive is an artist's name or a catalogue identifier, never who asks, what they
listen to or their lists; the full table is in [providers.md](multiplatform/providers.md#contract). Each person can
also turn them off for themselves in **Personalizar Inicio**.

Recordings from your own HTTP sources are authorised in `config/sources.json`, next to `compose.yaml`
([example](../config/sources.example.json)).

### Memory and disk

The defaults suit a small server. The two copies of songs from outside are described in
[playback-and-cache.md](playback-and-cache.md#server-caches).

| Variable | Default | Unit | Meaning |
| --- | --- | --- | --- |
| `MUSIC_STREAM_BUFFER_MAX_BYTES` | `33554432` (32 MiB) | bytes | Memory for the songs from outside being played, all accounts together |
| `MUSIC_STREAM_BUFFER_ACCOUNT_BYTES` | `8388608` (8 MiB) | bytes | Each account's share of it when there is not enough for everybody |
| `MUSIC_CACHE_MAX_BYTES` | `2147483648` (2 GiB) | bytes | Disk for songs from sources with the `cache` permission. `0` keeps none |
| `MUSIC_CACHE_ACCOUNT_BYTES` | `536870912` (512 MiB) | bytes | Each account's share of it |
| `MUSIC_CACHE_TTL_SECONDS` | `604800` (7 days) | seconds | How long a song nobody plays stays on disk |
| `MUSIC_CACHE_MIN_FREE_BYTES` | `2147483648` (2 GiB) | bytes | Free disk below which no song is kept |
| `REQUIEM_LOW_MAX_MB`, `REQUIEM_LOW_MAX_DAYS` | `500`, `4` | MB, days | Data-saving copies of library songs |
| `REQUIEM_LOW_MIN_FREE_MB` | `2048` | MB | Free disk below which no data-saving copy is made |
| `MUSIC_FREE_SPACE_RESERVE_BYTES` | `1073741824` (1 GiB) | bytes | Free space that saving a song must leave in the music folder |

### The Python helper

The server is one Rust process. Python runs apart, only for what yt-dlp and YouTube Music need, and only while it
is needed. The library, playback of your own songs and the health check never start it.

| `REQUIEM_HELPER_MODE` | When Python runs | For |
| --- | --- | --- |
| `idle` (default) | From the first search or song from outside until `REQUIEM_HELPER_IDLE_SECONDS` (`60`) without work | Almost everybody |
| `ondemand` | Only during each piece of work | Very little memory; each search waits for it to start again (0.3–0.7 s measured) |
| `persistent` | Always | Constant use from outside, to save that wait |

`REQUIEM_HELPER_WORKERS` (`3`, from 1 to 16) is how many short tasks run at once.

### HTTPS and the Android app

The Android app only talks to an HTTPS origin. Put an HTTPS reverse proxy (Caddy, nginx, Traefik or
`tailscale serve`) in front of `127.0.0.1:8000`, set `MUSIC_PUBLIC_ORIGIN` to that origin and keep
`MUSIC_COOKIE_SECURE=true`.

## 3. Variants

| Scenario | Files |
| --- | --- |
| Usual install | `compose.yaml`: published, pinned images of Requiem and Navidrome |
| Your own Navidrome | `compose.minimo.yaml` |
| Sign-in with Authentik | `compose.yaml` + `compose.authentik.yaml` |
| Development from the code | any of the above + `compose.dev.yaml`, in a clone |

In all of them two short tasks run before the server on each `up` and end at once: `init` creates the folders and
Navidrome's technical key, and `convert` turns the data of a 0.X into 1.0's, once. Neither changes anything that
is already there.

### Your own Navidrome

`compose.minimo.yaml` starts Requiem alone and asks the Navidrome you already have. People sign in with their
Navidrome user. Playing, searching, lists, favourites, history and recommendations work. Creating accounts and
downloading, saving or removing songs do not: there Navidrome keeps managing its people and its files.

```sh
curl -fLO "https://github.com/davalonie/requiem/releases/download/v$V/compose.minimo.yaml"
cat > .env <<'FIN'
COMPOSE_FILE=compose.minimo.yaml
NAVIDROME_URL=http://host.docker.internal:4533
FIN
docker compose up -d --wait
```

`NAVIDROME_URL` is Navidrome's address **as Requiem's container reaches it**. `host.docker.internal` is this
machine; it needs Navidrome to listen on Docker's bridge and not only on `127.0.0.1`. For one in another Compose
project, join its network in a Compose file of your own.

### Sign-in with Authentik

`compose.authentik.yaml` adds OIDC sign-in. It needs, in `.env`: `MUSIC_PUBLIC_ORIGIN` (the HTTPS origin),
`MUSIC_OIDC_ISSUER` (the issuer URL Authentik shows for the provider), `MUSIC_OIDC_CLIENT_ID` and, optionally,
`MUSIC_OIDC_GROUP` (only members of that group may enter). The client secret Authentik gives you goes in
`secrets/oidc-client-secret`. Set `COMPOSE_FILE=compose.yaml:compose.authentik.yaml`. The full setup is in
[authentik.md](authentik.md).

### Development from the code

In a clone of this repository, `compose.dev.yaml` builds the image from the code instead of pulling it:

```sh
docker compose -f compose.yaml -f compose.dev.yaml up --build -d --wait
```

or keep `COMPOSE_FILE=compose.yaml:compose.dev.yaml` in `.env`. It compiles the Rust server: on a machine with
less than 8 GB of memory add `CARGO_BUILD_JOBS=2`. The development environment is in
[development.md](development.md).

## 4. What the stack generates and what to keep

You choose your own password in the interface. Everything else Requiem and Navidrome need is generated and never
replaced once it exists:

| File | Created by, when | Used by |
| --- | --- | --- |
| `runtime/keys/navidrome-admin.password` | `init`, first start | Requiem, to create accounts and libraries and to start scans in Navidrome |
| `runtime/keys/managed` | `init`, first start of a new installation | Marks that Requiem manages the accounts. Do not delete it |
| `runtime/data/credential.key` | Requiem, first start | Requiem, to encrypt sessions and OIDC links |

`secrets/oidc-client-secret` (Authentik) is yours to bring. `secrets/backup.key` is only needed by
`tools/release/deploy.py` for its encrypted backups; see [tools.md](tools.md#release).

| Folder | Contents | In the copy |
| --- | --- | --- |
| `runtime/data/` | Requiem's database and its key. `cache.db` is made again if missing | The database and the key |
| `runtime/navidrome/` | Navidrome's accounts, playlists, favourites, ratings and uploaded covers | Yes, apart from its cache |
| `runtime/keys/`, `secrets/`, `.env`, `config/`, the Compose files in use | Keys and configuration | Yes |
| `runtime/music/` | The songs | Those that cannot be downloaded again, or all with `--con-musica` |
| `runtime/cache/` | Copies the server makes again | No |

### Backing up

`requiem-backup.sh` makes **one `.tar.gz` with everything needed to restore**, while people listen or with Requiem
stopped. Download it next to `compose.yaml`. It also works with the version you have installed, so make a copy before
updating:

```sh
V=1.0.0-rc.5   # the last version published
curl -fLO "https://github.com/davalonie/requiem/releases/download/v$V/requiem-backup.sh" && chmod +x requiem-backup.sh
./requiem-backup.sh                 # without the songs that came from YouTube
./requiem-backup.sh --con-musica    # with all the music
```

The copy is left in `backups/`, or in the folder of `--salida`. At the end it says how many songs are inside, how many
would have to be downloaded again and how much it takes.

- **Which songs go in.** Everything except what Requiem downloaded from YouTube: uploaded MP3s, authorized sources and
  any file you copied by hand. In doubt, the song goes in. A song that people share is one file and counts once.
- **The list.** `backup/songs.json`, inside the copy, has every song with its path and its video, and whether it is
  inside. Requiem can [download the missing ones again](#bringing-back-the-songs-from-youtube), slowly and if YouTube
  still has them; `--con-musica` is the copy that needs nothing else.
- **The copy carries passwords and keys.** Only your user can read it. To keep it in another place, encrypt it with a
  password of your own, in a file: `--cifrar /root/requiem-clave.txt`. Without that password nobody can open it, you
  included.
- **It stops instead of leaving a bad copy** when the disk of the music is not mounted, there is no room, or a database
  is damaged. The file gets its name only after it has been read again and compared.
- **With your own Navidrome** (`compose.minimo.yaml`), its accounts, playlists and music are not within reach: copy them
  on their own.

It asks nothing and ends with an error code when it fails, so it can be scheduled. With cron, every Sunday at five:

```
0 5 * * 0  /srv/requiem/requiem-backup.sh --salida /mnt/copias --cifrar /root/requiem-clave.txt
```

It needs Docker and nothing else. The work is done inside Requiem's image, without network and with your folders
mounted read-only. It does not delete old copies.

### Restoring

In an empty folder, on the same computer or another one:

```sh
mkdir requiem && cd requiem
tar -xzf /mnt/copias/requiem-2027-01-03-050000.tar.gz
docker compose up -d --wait
```

An encrypted one is opened with OpenSSL:

```sh
openssl enc -d -aes-256-cbc -pbkdf2 -iter 600000 -pass file:/root/requiem-clave.txt \
  -in /mnt/copias/requiem-2027-01-03-050000.tar.gz.enc | tar -xz
```

Everything goes back to `runtime/`. If `.env` has `MUSIC_RUNTIME_DIR` or `MUSIC_DIR`, take those two lines out to use it
from there, or move what is inside `runtime/` to those folders, before the first start. If the owner of the files is
another one (`MUSIC_UID`), unpack it as root.

People sign in with their password and keep their lists, favourites and history. A song that was not in the copy keeps
its place in Navidrome's playlists, and appears there again when its file is back in the same path.

### Bringing back the songs from YouTube

After restoring a copy without the music, or losing the music folder, **Más → Recuperar canciones** lists what is
missing. Each person does it for their own library:

1. Look at the list and untick what you do not want. Songs that were missing before the rest come unticked: you may have
   removed them yourself.
2. If the music folder is empty, Requiem asks you to confirm it. Check first that its disk is mounted.
3. Choose **Recuperar**. It goes on with the app closed, and **Pausar** and **Seguir** stop it and take it up again.

Each song goes back to the same place, with the title, artist and album it had, so it is still in the same playlists and
favourites.

- **It is slow on purpose**: one song at a time, about 150 an hour. If YouTube asks for fewer requests, Requiem waits a
  quarter of an hour, then longer, and goes on by itself. You can listen meanwhile.
- **After a restart it waits for you.** Choose **Seguir**.
- **A video that is gone** stays in a list. You can look for another version, listen to it and use it in its place.
- **A song that people share** comes back for everybody who had it, even for somebody who left it out. Otherwise
  Navidrome could give one person's copy to another
  ([navidrome#6587](https://github.com/navidrome/navidrome/issues/6587)).
- **Songs that did not come from YouTube**, such as uploaded MP3s, only come back from a copy. The normal copy has them.

It needs `MUSIC_YOUTUBE_CAPABILITIES` to allow saving songs, as any download does.

If the encryption key (`credential.key`) is missing while there is encrypted data, Requiem refuses to start and says
which file to restore.

## 5. Updating

Requiem says when there is something to update, each time it is opened:

- **Whoever administers** hears of a newer version on GitHub. The server asks once a day at most, and only while an
  administrator uses it. Turn it off in Ajustes → *Versiones nuevas*. A stable version only hears of stable ones, a
  candidate also of candidates. Requiem never updates the server by itself.
- **The Android app** hears that its server is newer. With *Actualizar* it downloads the APK of that version from this
  project's GitHub, compares its checksum and hands it to Android, which asks for permission the first time.
- **The computer app** hears the same, with a link to the download.

*Ahora no* keeps quiet until the next version.

### Between 1.0 versions

Download the Compose files you use of the new version into the same folder, replacing the old ones, and run:

```sh
docker compose pull
docker compose up -d --wait
```

A new version may change the database, and an older one will not open it again: [make a copy](#backing-up) before. For a
running install, `tools/release/deploy.py` updates only the `music` service with an encrypted backup first; see
[tools.md](tools.md#release).

**1.0.0-rc.4 brings Navidrome 0.66.0**, which changes its own database the first time it starts:

- **Make the copy first.** To go back, Navidrome 0.64.2 needs the database of before. With the new one it starts and
  looks healthy, but tells everybody that their password is wrong. Stop Requiem, [restore the copy](#restoring) in an
  empty folder, and start the old Compose files there.
- **Do not put Navidrome 0.66 under an older Requiem.** Up to 1.0.0-rc.3 nobody could sign in. The Compose files of each
  version carry the pair that works. With your own Navidrome (`compose.minimo.yaml`) both orders work.
- **Nothing of yours changes**: songs, playlists, favourites, ratings and plays stay as they were. The albums of *Añadido
  recientemente* may come in another order: an album now has the date it came to your library, not the one of its files.
  A full scan is not needed.

### From 0.X to 1.0

1.0 is another server with another database. The first start converts yours and **only reads the 0.X folder**, so you
can go back. People, passwords, libraries, history, lists, favourites, imports and settings stay. Everybody signs in
again, and Aurral disappears: Requiem makes the recommendations itself, without keys or accounts.

1. **Be on 0.9.1**, the last 0.X, and check that no download or import is running.
2. **Stop it with its own files**, before replacing them. This also removes Aurral's container:

   ```sh
   docker compose down
   ```

3. **Copy** `runtime/music-app/`, `runtime/navidrome/`, `runtime/keys/`, `secrets/`, `.env` and the Compose files
   somewhere else.
4. **Download the new `compose.yaml`** (and `compose.authentik.yaml` if you use it) as in [Install](#1-install). In
   `.env`, take `compose.metadata.yaml` out of `COMPOSE_FILE`: it no longer exists, and neither does the Last.fm key.
5. **Try the conversion.** It says what it would do and leaves nothing behind:

   ```sh
   docker compose run --rm convert --from /srv/music-app --to /srv/data --check
   ```

6. **Start it.**

   ```sh
   docker compose up -d --wait
   docker compose logs convert   # what was converted
   ```

If the conversion needs a decision, for example about the history of somebody who was deleted, `up` stops there, the
log lists the rows, and 0.X's data is as it was. Run the command of step 5 without `--check` and with the option the
log names, and then `up` again. The options and everything that is converted are in
[conversion.md](multiplatform/conversion.md#rows-that-need-a-decision).

**Update the Android app** to the same version. An older app was made for 0.X: its Settings page, for example, still
asks about Aurral.

**Going back.** `docker compose down`, put the old Compose files, `.env` and the copy of `runtime/navidrome/` of step 3
back (1.0 updates Navidrome, and the old one cannot read the new database), and `docker compose up -d --wait`:
0.X finds its data as you left it. What people did in 1.0 meanwhile (listens, lists) stays in 1.0; the songs they
saved are in both. If you return to 1.0 later, its data is from the first conversion;
`docker compose logs convert` warns you when 0.X was used afterwards. To convert again, move `runtime/data/` away
first.

**When you trust 1.0**, and with a backup, you can delete what only 0.X used: `runtime/music-app/`,
`runtime/aurral/`, `runtime/keys/aurral*`, `runtime/keys/metadata-proxy.key`, `secrets/lastfm-api.key`,
`runtime/data/from-0.x/` and the files directly inside `runtime/cache/`.

### What changed in the options

| In 0.X | In 1.0 |
| --- | --- |
| `compose.metadata.yaml`, `secrets/lastfm-api.key` | Gone. Metadata is on without keys; `MUSIC_EXTERNAL_PROVIDERS=off` turns it off |
| `MUSIC_GENERATED_PLAYLIST_SIZE` in a Compose file of your own | In `.env`, like the rest |
| `MUSIC_CACHE_MAX_BYTES` (256 MiB) and `MUSIC_CACHE_TTL_SECONDS` (one day), fixed in `compose.yaml` | The same names in `.env`, now 2 GiB and 7 days, with a share for each account |
| `runtime/music-app/` | `runtime/data/` |
| `python -m homelab.accounts reset-password`, `python -m tools.bind_oidc` | `requiem-server reset-password` and `bind-oidc`; see [access.md](access.md#if-the-only-administrator-forgets-the-password) |
| Port 8001 (Aurral) and 8002 (metadata proxy), inside Docker | Gone |
| `compose.minimo.yaml` with `REQUIEM_PORT`, `NAVIDROME_PORT` and the profile `full` | `MUSIC_PORT`; Requiem alone with your Navidrome. For both together use `compose.yaml` |
| `YTDLP_COOKIES_FILE` | The same, in a Compose file of your own that also mounts the file. It is copied before use, so it can be read-only |

### Older installs

- **0.X with `compose.minimo.yaml`.** The new file converts `runtime/requiem/`. If you used the profile `full`, its
  Navidrome is not in the new file: keep it in a Compose file of your own and point `NAVIDROME_URL` to it.
- **Before 0.9.0** (Armonia, or Requiem 0.8 and earlier). Its data is not converted. Install 1.0 from scratch in a new
  folder, or with a new `MUSIC_RUNTIME_DIR`, and keep the old folder as a copy until you no longer need it. Stop the
  old stack first (`docker compose down` in its folder), because it uses the same port.

## Limitations

- Only `linux/amd64` has been tested.
- A song that two people have cannot be removed from one library yet ([access.md](access.md#writing-and-removing-songs)).
- Two copies of the server cannot use the same data folder: the second one refuses to start.
- Docker's private `library` network has no way out to the internet; `entry` does, and it is not a list of allowed
  domains.
- If Docker says `all predefined address pools have been fully subnetted`, give the project free subnets through an
  extra Compose file of your own.
