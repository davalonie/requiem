# Installation

These steps install the full stack on Linux with Docker Engine and Compose. Run them from the root of this
repository. The [main Compose file](../docker-compose.yml) starts Requiem with its web app, Navidrome and Aurral. Only Requiem is published, on `127.0.0.1:8000` by default.

## 1. Choose the owner of the data

Nothing has to be prepared by hand: on every start the short-lived `init` service creates the folders under
`runtime/` with the right owner and generates the technical keys in `runtime/keys/` (Navidrome's technical
administrator, Aurral's administrator and API key, and the metadata gateway's key). It never replaces an existing
key and never changes a folder that already holds data. Requiem's encryption key is created in
`runtime/music-app/credential.key` the first time it is needed.

The containers write as UID and GID 1000. To use another owner, set `MUSIC_UID` and `MUSIC_GID` in `.env` to the
values of `id -u` and `id -g`:

```sh
cp -n .env.example .env
```

## 2. Optional: artist metadata from Last.fm

Aurral can look up similar artists in Last.fm. To enable it, register an application at
[Last.fm](https://www.last.fm/api/account/create), save its **API key** in `secrets/lastfm-api.key` and enable the
[metadata Compose file](../compose.metadata.yaml). This command asks for the key without showing it:

```sh
python3 -c 'from getpass import getpass; from pathlib import Path; Path("secrets/lastfm-api.key").write_text(getpass("Last.fm API key: ").strip()+"\n")'
```

Add `COMPOSE_FILE=docker-compose.yml:compose.metadata.yaml` to `.env` so later starts keep it. Aurral's metadata
traffic then goes through a gateway in Requiem that only allows the metadata domains (see
[architecture.md](architecture.md#networks)). You can skip this step and start with library and history only.

## 3. Build and start

```sh
docker compose config --quiet
docker compose up --build -d --wait
```

To use a published image instead of building, set `MUSIC_IMAGE=ghcr.io/davalonie/requiem:<version>` in `.env`
and run `docker compose up -d --wait`.

## 4. Create the administrator account

Open `http://localhost:8000` (or connect the Android app to the server). A new install shows **Crear cuenta de
administrador**: choose a user name and a password and press **Crear cuenta**. Requiem creates that account as an
ordinary Navidrome user with its own private library (`runtime/music/<id>`) and its own Aurral account, already
linked, and signs you in. This account may add other people.

**Do this before publishing the server.** Until the administrator exists, the first person who reaches the
install can create it. Once created, every other browser or phone sees the usual sign-in, also after a restart.
If a service fails during the setup, press **Crear cuenta** again with the same name and password: it completes the
same account.

## 5. Reach it from your phone and other devices

The Android app only talks to an HTTPS origin. Put an HTTPS reverse proxy (or `tailscale serve`) in front of
`127.0.0.1:8000` and set `MUSIC_PUBLIC_ORIGIN` in `.env` to that origin, for example
`https://music.example`. Keep `MUSIC_COOKIE_SECURE=true`.

## Options in `.env`

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_BIND`, `MUSIC_PORT` | `127.0.0.1`, `8000` | Where Requiem listens on the host |
| `MUSIC_UID`, `MUSIC_GID` | `1000` | Owner of the files the containers write |
| `MUSIC_IMAGE` | `requiem:local` | Image of the `music` service |
| `MUSIC_APP_NAME` | `Requiem` | Name shown in the web app (applied when the image is built) |
| `MUSIC_PUBLIC_ORIGIN` | empty | The HTTPS origin users open |
| `MUSIC_YOUTUBE_CAPABILITIES` | empty (YouTube off) | Any of `stream,offline,persist`; see [library.md](library.md#youtube-permissions) |

Two server settings are not read from `.env`; set them for the `music` service in a local Compose file of your
own (for example `compose.local.yaml`, added to `COMPOSE_FILE`):

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_DELETE_USERS` | empty | Comma-separated accounts allowed to delete files; see [access.md](access.md) |
| `MUSIC_GENERATED_PLAYLIST_SIZE` | `30` | Songs per generated list (10–50); see [recommendations.md](recommendations.md) |

Persistent data and keys live in `runtime/` (the keys in `runtime/keys/` and `runtime/music-app/credential.key`).
Back it up together with `secrets/` (only the credentials you brought, such as Last.fm's) and your `.env`. If the
encryption key is missing while there is encrypted data, Requiem refuses to start and says which file to restore.

## Older installs and an external Navidrome

The [minimal Compose file](../compose.minimo.yaml) keeps the earlier layout (Requiem alone, or with its own
Navidrome). If you already have data with it, keep using it in the same directory and with the same project
name. To try the full stack side by side, use another clone and another `MUSIC_PORT`, so data and secrets stay
apart. If Docker says `all predefined address pools have been fully subnetted`, give the test project free
subnets through an extra local Compose file.

- With the Navidrome of the old `full` profile: `docker compose -f compose.minimo.yaml --profile full up --build -d`.
  Navidrome listens on `localhost:4533` and Requiem on `localhost:8000`.
- With an external Navidrome: set `NAVIDROME_URL` and the shared folder `MUSIC_DIR` in `.env` and run
  `docker compose -f compose.minimo.yaml up --build -d`.

## Updating

Pull the new version (or set the new `MUSIC_IMAGE` tag) and run `docker compose up --build -d --wait`. For a
running install, `tools/release/deploy.py` updates only the `music` service with an encrypted backup first; see
[tools.md](tools.md#release).
