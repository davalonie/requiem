# Access and library files

Requiem signs accounts in through Navidrome (or Authentik, see [authentik.md](authentik.md)). Assign each account
its library in Navidrome before importing music. Requiem and Navidrome must see the same files at their own
mount points (`/music` in both containers of the main Compose file).

## Accounts

On the main Compose file Requiem manages the accounts itself. The administrator created on the first start (see
[installation.md](installation.md#4-create-the-administrator-account)) finds **Cuentas** in **Más → Ajustes y
cuenta**, on the web and in the app:

- **Dar de alta**: user name and password. The person gets an ordinary Navidrome user, a private folder
  `runtime/music/<id>` with its own library, and an Aurral account linked to their history. If a service fails,
  the row says what is pending: **Reintentar** finishes the recommendations, and sending the same name and password
  again completes a library left halfway.
- **Restablecer acceso**: a new password; the account keeps its identity, library and history, and its open
  sessions are closed.
- **Desactivar**: closes its sessions and refuses new sign-ins; its music and history stay. **Activar** gives
  access back.

Every operation is checked on the server: an ordinary account cannot use them. Navidrome itself is not published.

### If the only administrator forgets the password

From the server's console, in the directory of the install:

```sh
docker compose exec music python -m homelab.accounts reset-password NAME
```

It asks for the new password twice without showing it, keeps the same account (library, history and
administrator role) and closes its open sessions.

## Writing and deleting files

Requiem writes downloaded files to a temporary directory and checks the permissions again before moving them into
the library. Each user writes only into the library folder that Navidrome assigns to them.

Deleting songs needs a Navidrome administrator account **and** an explicit entry in `MUSIC_DELETE_USERS`
(comma-separated user names) on the `music` service. The main Compose file sets it empty, so nobody can delete
files until you override it in a local Compose file (see [installation.md](installation.md#options-in-env)).

## Ports

The web app and Android use Requiem's public API on port 8000. Internal port 8001 is reserved for the stack's
integrations (Aurral) and must never be published. The local Compose publishes the web app on the loopback
interface only; set up HTTPS in front of it to open the library from other devices.

## Backups

Keep the installation keys and the music apart. `runtime/` (with `runtime/keys/` and
`runtime/music-app/credential.key`) and `secrets/` hold private state. Include both in
your backups and test a restore before moving to another server. `tools/release/deploy.py` also writes an
encrypted backup of Requiem's data and configuration to `backups/` before each update.
