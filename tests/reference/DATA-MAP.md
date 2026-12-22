# 0.X data map

Every table the reference revision `5912539` can create, what it holds and what 1.0 does
with it (#74, #76, #90). `outbox` is no longer created: music.db v5 drops it (Koito, #22).
That leaves 27 live tables. The **logical collection** column names the view in
`harness/state.py` that captures compare. A 1.0 adapter must rebuild the same view from its
own schema.

Classes: **fact** (user data to migrate), **job** (recoverable work), **cache** (rebuildable),
**secret**, **aurral** (removed with Aurral, #54).

## requiem.db (`db.py`, schema version 1)

| Table | Owner key | Class | Logical collection | 1.0 |
| --- | --- | --- | --- | --- |
| `sessions` | `user_id` (Navidrome id), `id` = SHA-256 of the bearer | secret | `sessions` (count per account) | #77. Not migrated: sign in again, or migrate after review. The Subsonic token is Fernet-encrypted with `credential.key`. |
| `oidc_links` | `issuer`+`subject` → `user_id` | fact + secret | `oidc_links` | #77. Keep the link and re-encrypt the credential. |
| `oidc_tickets` | `key` | job (minutes) | none | #77. Drop on migration. |
| `downloads` | column `username` holding `nd:` + Navidrome id | fact/job | `downloads` | #85, done. A `download` job plus a `downloads` row owned by the account id; the song as asked for in `track_reports`; the file relative to the library. In-flight rows become `error` at start-up (captured in `jobs`). |
| `playlist_imports` | `owner` = `nd:` + id, JSON `payload` | job | `imports` | #85, done. A `playlist_import` job, its `imports` header (destination, phase, source info) and one `import_positions` row per position with its candidates; `paused` stays `paused`. |
| `manual_inbox` | `owner`, unique (`owner`, `origin_import_id`, `origin_index`) | job | `manual_inbox` | #85, done. `inbox_items`, keeping the origin's name and id; `saved` is the state `ready`. The payload's `uploadMarker` and `libraryRoot` become the columns `upload_marker` and `library_id`. |
| `import_batches` | `owner`, JSON `payload` | job | `import_batches` | #85, done. An `import_batch` job (proposal `queued`, then `running`, `paused`, `done`), its `import_batches` header (source, pause reason) and one `import_batch_playlists` row per playlist, with its import. The Spotify application id is the account setting `spotify_login_client_id`. |
| `music_preferences` | (`owner`, `key`) with string prefixes `recent:`, `track:`, home settings… | fact | `preferences` | #76. Split by kind. 5,000-item cap for `track:`, 20 for `recent:`. |

## music.db (`homelab/store.py`, schema version 6, plus lazily created tables)

| Table | Owner key | Class | Logical collection | 1.0 |
| --- | --- | --- | --- | --- |
| `play_events` | (`owner`, `id`) | fact | `listens` | #80. Per account event id: the same id in two accounts is two plays (captured). `canonical` keeps the resolved local track. |
| `artist_identities` | (`owner`, `name`, `mbid`) | cache | none | #80, #86. Rebuildable from history. |
| `playlists` | (`owner`, `id`), `revision`, `items` JSON with entry ids | fact | `mixed_playlists` | #79. Order, revision and duplicates by position (captured). |
| `playlist_covers` | (`kind`, `id`), `owner`, `token` | fact | to do | #79. Owner-checked on read. |
| `accounts` | `username` (NOCASE), `user_id` | fact | `accounts` | #77. Drop the `aurral` column. |
| `setup_claim` | single row | job | none | #77 |
| `publication_intents` | (`library`, `source`, `path`) | job | none | #78, #85, done for saved sources and downloads. Journal of the shared store (#18). |
| `credentials` | (`owner`, `service`) | secret | none | #54. Aurral credentials only: drop. |
| `integration_accounts` | `owner` | aurral | none | #54. Drop. |
| `aurral_unlinked` | `owner` | aurral | none | #54. Drop. |
| `matches` | (`owner`, `key`) with `expires` | cache | none | #85. Rebuildable. |
| `recommendations` | `id`, `owner` | cache | none | #87. Rebuild. |
| `generated_playlists` | (`owner`, `key`) with state and error | cache | to do (#88) | #88. Regenerate. A saved copy is a `playlists` row. |
| `discovery_identity` | (`owner`, `name`) | cache | none | #86. Re-resolve against MusicBrainz. |
| `discovery_personal` | `owner` | cache | none | #87 |
| `discovery_weekly` | `owner`, Aurral `flow` | aurral | none | #54. Drop. |
| `release_cache` | `artist` (global) | cache | none | #89 |
| `release_calendar` | `owner` | cache | none | #89 |
| `release_resolved` | (`owner`, `id`) | cache | none | #89 |

## Outside the databases

| Data | Class | 1.0 |
| --- | --- | --- |
| `credential.key` (or `MUSIC_SECRET_KEY_FILE`) | secret | Required to read `sessions.token` and `oidc_links.credential`. Start-up refuses encrypted data without it (#19). Keep in every backup. |
| `keys/managed`, `runtime/keys/*` | secret | #77, #91 |
| `music/.store` and the hard links in each library | fact | #78. Navidrome stays the library. |
| Navidrome playlists, stars and ratings | fact (external) | Owned by Navidrome. Captures check them as `navidrome.*`. |

## Findings while building the captures

- `downloads.username` holds `nd:u-…`, not a user name. A seed that used the name made
  `/api/downloads` silently empty.
- Jobs live in memory. After a restart `/api/status/{id}` answers from the database row, and
  an interrupted download reads `error: interrupted by restart`.
- Ownership mixes three forms: the bare Navidrome id (`play_events`, `playlists`), `nd:` + id
  (`downloads`, `playlist_imports`) and the user name (`accounts.username`). 1.0 should use
  one stable owner id (#76).
