# Installation

Requiem runs as a Compose stack: Requiem (web app and API), Navidrome (the music library) and Aurral
(recommendations). Only Requiem's port is published; the other two live on private Docker networks. You need
Linux with Docker Engine and Compose v2. You do not need to clone this repository, build images or install Python.

**Tested architecture:** `linux/amd64`. `linux/arm64` (Raspberry Pi, ARM NAS) has not been validated yet; it will
be announced here once the whole stack has been checked on it.

## 1. Install

Download the files of the version you install into an empty folder and start it:

```sh
mkdir requiem && cd requiem
V=0.9.0   # the version you install
for f in compose.yaml compose.metadata.yaml compose.authentik.yaml; do
  curl -fLO "https://github.com/davalonie/requiem/releases/download/v$V/$f"
done
docker compose up -d --wait
```

Open `http://localhost:8000`. A new install shows **Crear cuenta de administrador**: choose a user name and a
password and press **Crear cuenta**. That account gets its own private library and recommendations, and it may add
other people from **Más → Ajustes y cuenta → Cuentas** (see [access.md](access.md#accounts)).

**Create the administrator before publishing the server.** Until it exists, the first person who reaches the
install can create it. Once it exists every other browser or phone sees the usual sign-in, also after a restart. If
a service fails during the setup, press **Crear cuenta** again with the same name and password: it completes the
same account.

`compose.yaml` works without a `.env` file and without preparing any key by hand. Add your music to your library
folder (`runtime/music/<your id>/`, or the folder of `MUSIC_DIR`) or download it from the app.

## 2. Choose the options

All options go in a `.env` file next to `compose.yaml` and are optional:

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_PUBLIC_ORIGIN` | empty | The HTTPS origin people open, for example `https://musica.ejemplo.es` (needed for the Android app) |
| `MUSIC_BIND`, `MUSIC_PORT` | `127.0.0.1`, `8000` | Interface and port where Requiem listens on the host |
| `MUSIC_DIR` | `./runtime/music` | Folder with the music on the host; each account gets a subfolder |
| `MUSIC_UID`, `MUSIC_GID` | `1000` | Owner of the files the containers write (`id -u`, `id -g`) |
| `COMPOSE_FILE` | `compose.yaml` | Add-ons to enable, separated by `:` (see below) |
| `MUSIC_YOUTUBE_CAPABILITIES` | empty (YouTube off) | Any of `stream,offline,persist`; see [library.md](library.md#youtube-permissions) |
| `MUSIC_COOKIE_SECURE` | `true` | Set `false` only to try it over plain HTTP from another machine |
| `MUSIC_IMAGE` | the published image of the version | Another Requiem image (`compose.dev.yaml` uses `requiem:local`) |

A typical homelab `.env`:

```sh
MUSIC_PUBLIC_ORIGIN=https://musica.ejemplo.es
MUSIC_DIR=/mnt/musica
MUSIC_UID=1000
MUSIC_GID=1000
```

Two server settings are not read from `.env`; set them for the `music` service in a local Compose file of your
own (for example `compose.local.yaml`, added to `COMPOSE_FILE`):

| Variable | Default | Meaning |
| --- | --- | --- |
| `MUSIC_DELETE_USERS` | empty | Comma-separated accounts allowed to delete files; see [access.md](access.md) |
| `MUSIC_GENERATED_PLAYLIST_SIZE` | `30` | Songs per generated list (10–50); see [recommendations.md](recommendations.md) |

### HTTPS and the Android app

The Android app only talks to an HTTPS origin. Put an HTTPS reverse proxy (Caddy, nginx, Traefik or
`tailscale serve`) in front of `127.0.0.1:8000`, set `MUSIC_PUBLIC_ORIGIN` to that origin and keep
`MUSIC_COOKIE_SECURE=true`. Run `docker compose up -d --wait` after changing `.env`.

## 3. Variants

| Scenario | Files | Status |
| --- | --- | --- |
| Usual install | `compose.yaml`: published, pinned images of Requiem, Navidrome and Aurral; the `init` service prepares the data | Available |
| External metadata | `compose.yaml` + `compose.metadata.yaml` | Available |
| Sign-in with Authentik | `compose.yaml` + `compose.authentik.yaml` | Available |
| Development from the code | `compose.yaml` + `compose.dev.yaml` in a clone | Available |
| Light install (Requiem and Navidrome, without Aurral) | — | Under study: account setup, library, playback and statistics without Aurral still have to be verified |
| External Navidrome | — | Under study: who manages its accounts and libraries has to be decided |
| Older installs | `compose.minimo.yaml` | Kept only for installs that already use it (see the end of this guide) |

### External metadata (Last.fm, Deezer, MusicBrainz)

An example: if you often listen to an artist, Aurral asks Last.fm for similar artists to prepare your mixes, and
Requiem's release calendar looks up that artist's new releases in MusicBrainz and Deezer. Aurral stays on a
private network: its HTTPS requests go through a gateway inside Requiem that only allows `ws.audioscrobbler.com`,
`api.deezer.com`, `musicbrainz.org` and `lidarrapi.brainzmash.cc` (see
[architecture.md](architecture.md#networks)).

With metadata off, the library, playback and your listening history work the same. Recommendations lose the
information those lookups give, and the calendar stops looking for new releases.

To enable it, register an application at [Last.fm](https://www.last.fm/api/account/create) and save its **API key**
in `secrets/lastfm-api.key`. This command asks for the key without showing it:

```sh
mkdir -p secrets
(umask 077; read -rsp 'Last.fm API key: ' k; echo; printf '%s\n' "$k" > secrets/lastfm-api.key)
echo 'COMPOSE_FILE=compose.yaml:compose.metadata.yaml' >> .env
docker compose up -d --wait
```

The gateway's own key is generated on the first start (`runtime/keys/metadata-proxy.key`). To go back to the base
install, remove the `COMPOSE_FILE` line from `.env` and run `docker compose up -d --wait` again.

### Sign-in with Authentik

`compose.authentik.yaml` adds OIDC sign-in. It needs, in `.env`: `MUSIC_PUBLIC_ORIGIN` (the HTTPS origin),
`MUSIC_OIDC_ISSUER` (the issuer URL Authentik shows for the provider), `MUSIC_OIDC_CLIENT_ID` and, optionally,
`MUSIC_OIDC_GROUP` (only members of that group may enter). The client secret Authentik gives you goes in
`secrets/oidc-client-secret`. The full setup is in [authentik.md](authentik.md).

To combine both add-ons: `COMPOSE_FILE=compose.yaml:compose.metadata.yaml:compose.authentik.yaml`.

### Development from the code

In a clone of this repository, `compose.dev.yaml` builds Requiem from `./middleware` instead of pulling it:

```sh
docker compose -f compose.yaml -f compose.dev.yaml up --build -d --wait
```

or keep `COMPOSE_FILE=compose.yaml:compose.dev.yaml` in `.env`. The development environment is in
[development.md](development.md).

## 4. What the stack generates and what to keep

You choose your own password in the interface. Everything else Requiem and its services need is generated and
never replaced once it exists:

| File | Created by, when | Used by |
| --- | --- | --- |
| `runtime/keys/navidrome-admin.password` | `init`, first start | Requiem, to create accounts and libraries and to start scans in Navidrome |
| `runtime/keys/aurral-admin.password`, `runtime/keys/aurral.key` | `init`, first start | Aurral, and Requiem to create each person's Aurral account |
| `runtime/keys/metadata-proxy.key` | `init`, first start | Aurral and Requiem's gateway, only with the metadata add-on |
| `runtime/music-app/credential.key` | Requiem, the first time it encrypts something | Requiem, to encrypt sessions and linked accounts |

Each person's Aurral account and the private link to their history are created and kept inside Requiem's database.
The credentials a provider gives you are yours to bring: `secrets/lastfm-api.key` (Last.fm) and
`secrets/oidc-client-secret` (Authentik). `secrets/backup.key` is only needed by `tools/release/deploy.py` for its
encrypted backups; see [tools.md](tools.md#release).

**Back up** `runtime/` (music, databases and keys), `secrets/` and `.env`. If the encryption key is missing while
there is encrypted data, Requiem refuses to start and says which file to restore.

## 5. Updating

Download the `compose.yaml` (and the add-ons you use) of the new version into the same folder, replacing the old
ones, and run:

```sh
docker compose pull
docker compose up -d --wait
```

Data and keys in `runtime/` stay. During the beta a new version may change the database schema: copy
`runtime/music-app/` before updating, because an older version will not open it again. For a running install,
`tools/release/deploy.py` updates only the `music` service with an encrypted backup first; see
[tools.md](tools.md#release).

### Updating an install made before `compose.yaml`

Installs started with `docker-compose.yml` and `scripts/prepare.py` keep their Navidrome users and their usual
sign-in: Requiem only manages accounts (and shows **Crear cuenta de administrador**) on installs the `init` service
created from scratch. Before the first start with the new files:

1. Copy the database folder: `cp -a runtime/music-app runtime/music-app.before-0.9`.
2. In `.env`, replace `docker-compose.yml` with `compose.yaml` in `COMPOSE_FILE`, and keep your `MUSIC_IMAGE`.
3. Keep Aurral's keys and the gateway's: `init` never replaces a key that exists.

   ```sh
   install -d -m 700 runtime/keys
   cp -p secrets/aurral-admin.password secrets/aurral.key secrets/metadata-proxy.key runtime/keys/ 2>/dev/null
   ```

4. Keep Requiem's encryption key and the linked accounts where they were, with a local Compose file
   `compose.local.yaml` added at the end of `COMPOSE_FILE`:

   ```yaml
   services:
     music:
       environment:
         MUSIC_SECRET_KEY_FILE: /run/secrets/credential_key
         MUSIC_INTEGRATIONS_FILE: /run/secrets/integrations.json
       secrets:
         - credential_key
         - {source: integrations, target: integrations.json}
   secrets:
     credential_key: {file: ./secrets/credential.key}
     integrations: {file: ./secrets/integrations.json}
   ```

If the encryption key is not found, Requiem refuses to start instead of making a new one.

## Older installs and an external Navidrome

The [minimal Compose file](../compose.minimo.yaml) keeps the earlier layout (Requiem alone, or with its own
Navidrome) and builds from a clone. If you already have data with it, keep using it in the same directory and with
the same project name. To try the full stack side by side, use another folder and another `MUSIC_PORT`, so data
and keys stay apart. If Docker says `all predefined address pools have been fully subnetted`, give the test
project free subnets through an extra local Compose file.

- With the Navidrome of the old `full` profile: `docker compose -f compose.minimo.yaml --profile full up --build -d`.
  Navidrome listens on `localhost:4533` and Requiem on `localhost:8000`.
- With an external Navidrome: set `NAVIDROME_URL` and the shared folder `MUSIC_DIR` in `.env` and run
  `docker compose -f compose.minimo.yaml up --build -d`.
