# Access and library files

Requiem signs accounts in through Navidrome (or Authentik, see [authentik.md](authentik.md)). Assign each account
its library in Navidrome before importing music. Requiem and Navidrome must see the same files at their own
mount points (`/music` in both containers of the main Compose file).

## Accounts

On the main Compose file Requiem manages the accounts itself. The administrator created on the first start (see
[installation.md](installation.md#1-install)) finds **Cuentas** in **Más → Ajustes y
cuenta**, on the web and in the app:

- **Dar de alta**: user name and password. The person gets an ordinary Navidrome user, a private folder
  `runtime/music/<id>` with its own library. If Navidrome fails halfway, the row says so: **Reintentar** assigns the
  library, and sending the same name and password again completes an account that was not created.
- **Restablecer acceso**: a new password; the account keeps its identity, library and history, and its open
  sessions are closed.
- **Desactivar**: closes its sessions and refuses new sign-ins; its music and history stay. **Activar** gives
  access back.

Every operation is checked on the server: an ordinary account cannot use them. Navidrome itself is not published.

### If the only administrator forgets the password

From the server's console, in the directory of the install, with Requiem stopped (one program at a time may use its
data) and Navidrome running:

```sh
docker compose stop music
docker compose run --rm music reset-password NAME
docker compose start music
```

It asks for the new password without showing it, keeps the same account (library, history and administrator role) and
closes its open sessions.

## Writing and removing songs

Each song is kept once, in `runtime/music/.store/`, a folder that is not part of any Navidrome library. A user's
library folder (`runtime/music/<id>/`) holds a hard link to it for every song that user saved, so each person sees
only their own songs while the audio is on disk only once. When a second person saves a song someone already has,
Requiem links the stored copy instead of downloading it again; its tags and cover are the same for everyone.

Requiem writes downloaded files to a temporary directory and checks the permissions again before storing and linking
them. Each user writes only into the library folder that Navidrome assigns to them.

Anyone can remove a song from their own library (**Quitar de tu biblioteca**) when nobody else has saved it: the song
leaves their library and playlists, and its stored copy is deleted. A song someone else has too is not removed for
now. Navidrome 0.65 and earlier would take the other person's copy for the removed one and give it a new identity, so
that person's playlists, favourites and ratings would lose it ([navidrome#6587](https://github.com/navidrome/navidrome/pull/6587)).
Once Navidrome fixes it, removing a shared song will only remove your link and the others keep it.

Sharing a playlist links its songs into the library of everyone who has it, so from then on none of them can remove
those songs from their library (they can still take them out of the playlist); see
[library.md](library.md#shared-playlists). A song put in a library folder by hand also gets its copy in the store then.

Hard links need the store and the libraries on the same filesystem: keep the whole `MUSIC_DIR` on one disk. Some
network shares do not support hard links.

## Ports

The web app and Android use Requiem's API on port 8000, the only one it listens on. The local Compose publishes it on
the loopback interface only; set up HTTPS in front of it to open the library from other devices.

## Backups

Keep the installation keys and the music apart. `runtime/` (with `runtime/keys/` and `runtime/data/credential.key`)
and `secrets/` hold private state. [What to copy and how](installation.md#4-what-the-stack-generates-and-what-to-keep);
test a restore before moving to another server. `tools/release/deploy.py` also writes an
encrypted backup of Requiem's data and configuration to `backups/` before each update.
