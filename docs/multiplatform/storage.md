# Storage of 1.0 (proposal under review)

[Plan index](README.md) · Schema [#76](https://github.com/davalonie/requiem/issues/76) · Server [#75](https://github.com/davalonie/requiem/issues/75) · Data map [`tests/reference/DATA-MAP.md`](../../tests/reference/DATA-MAP.md)

**Status: proposal.** Nothing here is implemented. It is presented for review before the schema
and the migrator are written (#76). The figures come from `tools/lab/storage_bench.py`, which
builds the 0.X layout and this one with the same synthetic data.

## Principles

1. **One owner key.** Every private row hangs from `accounts.id`. That is a local integer bound
   to the stable Navidrome user id. 0.X mixes three forms: the bare Navidrome id, `nd:` + id, and
   the user name. 1.0 reads all three only once, during migration.
2. **Facts apart from caches.** User data lives in `requiem.db` and is backed up. Everything
   rebuildable from providers lives in `cache.db`. It can be deleted at any time, is never
   migrated, and is not backed up.
3. **Columns for what is queried, JSON only for what is shown whole.** 0.X decodes every listen
   and every playlist in Python to count artists or pick suggestions. 1.0 queries columns.
4. **Integers inside, public ids outside.** Rows join on `INTEGER PRIMARY KEY`. UUIDs that
   clients see (event ids, playlist ids, entry ids) are kept as 16-byte BLOBs with a unique index.
5. **Explicit bounds.** Every table that grows without user action has a cap or an expiry, written
   below.

## Files and connections

| File | Holds | Backup | Lost or corrupt |
| --- | --- | --- | --- |
| `requiem.db` | accounts, listens, playlists, preferences, jobs, identities seen in the library | yes, with `credential.key` | restore the backup |
| `cache.db` | provider answers, store calendars, artist identities resolved externally | no | delete it: it refills |

- WAL mode, `foreign_keys=ON`, `busy_timeout=5000`, `synchronous=NORMAL`, and `STRICT` tables.
- **One writer** per file: a single connection behind a queue in the Tokio server. Every write is
  a short transaction. Several **read-only connections** read in parallel, and
  `spawn_blocking` keeps reads off the async threads. A busy database answers 503 with
  `Retry-After` after the timeout. It never hangs a request.
- Personal derived data (recommendations, generated playlists, per-account calendar) stays in
  `requiem.db`, because SQLite enforces foreign keys only within one file and those rows must
  disappear with their account. They are marked *cache* below: they may be dropped and rebuilt.

## Versions and migrations

- `PRAGMA user_version` holds the schema version. A `schema_migrations` table records version,
  name, SHA-256 of the SQL and date.
- At start the server opens each file **read-only first**. A version newer than the binary
  stops start-up before any write. The same happens with an unknown file or a checksum mismatch.
  The future-version test of 0.X is kept.
- Each migration runs in one `BEGIN IMMEDIATE` transaction. `foreign_key_check` must be empty
  before commit. A migration either completes or leaves the file untouched.
- An empty installation is created by the same migrations from version 0. Running them twice is
  a no-op (the idempotence test of #76).

## `requiem.db`

### Accounts and access (#77)

```sql
accounts (
  id INTEGER PRIMARY KEY,
  navidrome_user_id TEXT NOT NULL UNIQUE,     -- stable identity
  username TEXT NOT NULL COLLATE NOCASE UNIQUE,  -- display and sign-in name; may change
  role TEXT NOT NULL CHECK (role IN ('admin','user')),
  state TEXT NOT NULL CHECK (state IN ('active','disabled')),
  library_id INTEGER,
  created_at_ms INTEGER NOT NULL)
sessions (id BLOB PRIMARY KEY, account_id → accounts ON DELETE CASCADE, salt BLOB, token BLOB,
  credential_version INTEGER, is_admin INTEGER, expires_at_ms INTEGER)   -- index (expires_at_ms)
oidc_links (issuer, subject, account_id UNIQUE → accounts, credential BLOB, PRIMARY KEY (issuer, subject))
setup_claim (id INTEGER PRIMARY KEY CHECK (id = 1), username, created_at_ms)
```

Login tickets of OIDC live in memory: they last minutes and a restart may cancel them. The
`aurral` column, `credentials`, `integration_accounts` and `aurral_unlinked` are not carried over
(#54).

### Music identities

The library, YouTube and the providers name the same song differently. 1.0 keeps three levels
and never merges them silently.

```sql
artists (id INTEGER PRIMARY KEY, name TEXT NOT NULL, mbid TEXT UNIQUE)
recordings (id INTEGER PRIMARY KEY, mbid TEXT UNIQUE)          -- one MusicBrainz recording
isrcs (isrc TEXT NOT NULL CHECK (isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
       recording_id → recordings, source TEXT NOT NULL,         -- 'musicbrainz' | 'tag' | 'store'
       PRIMARY KEY (isrc, recording_id)) WITHOUT ROWID
tracks (id INTEGER PRIMARY KEY,
        source TEXT NOT NULL CHECK (source IN ('navidrome','youtube','authorized_http')),
        source_id TEXT NOT NULL, title TEXT NOT NULL, artist_credit TEXT NOT NULL,
        album TEXT NOT NULL, duration_ms INTEGER, isrc TEXT,       -- as read from the file or source
        recording_id → recordings, resolved_track_id → tracks,      -- 0.X `canonical`
        UNIQUE (source, source_id))
track_artists (track_id → tracks ON DELETE CASCADE, position INTEGER, artist_id → artists,
               PRIMARY KEY (track_id, position)) WITHOUT ROWID       -- index (artist_id)
```

- **A track** is something that can be played: a Navidrome song, a YouTube video, an authorised
  URL. Its `(source, source_id)` is what clients send today.
- **A recording** is the musical work as MusicBrainz knows it. Several tracks may point to one
  recording: the library copy, the YouTube video, a remaster.
- **ISRC** links tracks and recordings, without replacing either.
  - One ISRC may belong to several MusicBrainz recordings, and one recording may have several
    ISRCs. That is why the relation is many-to-many, with its source.
  - A track keeps the ISRC it carried, validated like 0.X (`^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$`).
  - Matching order: recording MBID; then an ISRC that maps to exactly one recording; then title,
    credited artist and duration within 3 s.
  - An ISRC with several recordings never decides alone.
- **`resolved_track_id`** replaces the `canonical` JSON of 0.X. A listen played from YouTube
  and later matched with the library points to both. Statistics count the resolved one, while the
  original stays as evidence.
- **Navidrome ids** change when a file moves. A rescan that loses a `source_id` re-matches by the
  same order. A track nobody references is deleted by the weekly maintenance.

### Listening (#80)

```sql
listens (id INTEGER PRIMARY KEY,
         account_id → accounts ON DELETE CASCADE,
         event_id BLOB NOT NULL,              -- the client's UUID, 16 bytes
         track_id → tracks,
         started_at_ms INTEGER NOT NULL, listened_ms INTEGER NOT NULL,
         content_hash BLOB NOT NULL,          -- 16 bytes of SHA-256 of the canonical event
         UNIQUE (account_id, event_id))
INDEX listens_account_started (account_id, started_at_ms)
INDEX listens_account_track   (account_id, track_id, started_at_ms)
```

- **The same event id in two accounts is two listens.** The unique key starts with the account
  (the acceptance criterion of #76, and captured from 0.X).
- **A retried event with the same content counts once.** A different content under the same id
  answers 409. 0.X compares the stored JSON text, while 1.0 compares a hash of the canonical form.
  The migration computes that hash from the 0.X payload, so a phone that retries after the update
  is still recognised.
- Listens are facts: there is no automatic deletion. Deleting an account deletes its listens.

### Playlists (#79)

```sql
playlists (id INTEGER PRIMARY KEY, public_id BLOB NOT NULL UNIQUE,
           account_id → accounts ON DELETE CASCADE, name TEXT NOT NULL,
           revision INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL)   -- index (account_id)
playlist_entries (playlist_id → playlists ON DELETE CASCADE, position INTEGER NOT NULL,
                  entry_id BLOB NOT NULL, track_id → tracks,
                  PRIMARY KEY (playlist_id, position), UNIQUE (playlist_id, entry_id)) WITHOUT ROWID
INDEX playlist_entries_track (track_id)
playlist_covers (kind TEXT, playlist_ref TEXT, account_id → accounts ON DELETE CASCADE,
                 token BLOB UNIQUE, image BLOB, PRIMARY KEY (kind, playlist_ref))
```

- **Order, revision and duplicates are kept.** Order is `position`. A track repeated in one list
  has two entries with their own `entry_id`. A write carries the revision it read, and a stale
  revision answers 409, as in 0.X.
- A save rewrites the entries of one list in one transaction. That costs at most 500 rows, the
  0.X limit.

### Preferences

0.X keeps everything in `music_preferences` with key prefixes. 1.0 splits it by kind:

```sql
recent_playlists (account_id → accounts ON DELETE CASCADE, kind TEXT, ref TEXT, name TEXT,
                  played_at_ms INTEGER, PRIMARY KEY (account_id, kind, ref))   -- cap 20 per account
track_preferences (account_id → accounts ON DELETE CASCADE, track_id → tracks,
                   favorite INTEGER, rating INTEGER CHECK (rating BETWEEN 0 AND 5),
                   updated_at_ms INTEGER, PRIMARY KEY (account_id, track_id))   -- cap 5,000 per account
account_settings (account_id → accounts ON DELETE CASCADE, key TEXT, value TEXT,
                  updated_at_ms INTEGER, PRIMARY KEY (account_id, key))         -- home, import client id…
```

Navidrome favourites and ratings stay in Navidrome. `track_preferences` holds only tracks that
are not Navidrome tracks, as in 0.X.

### Jobs (#85)

```sql
jobs (id BLOB PRIMARY KEY, account_id → accounts ON DELETE CASCADE,
      kind TEXT NOT NULL CHECK (kind IN ('download','playlist_import','import_batch','manual_inbox')),
      state TEXT NOT NULL CHECK (state IN ('queued','running','paused','done','error','cancelled')),
      created_at_ms INTEGER, updated_at_ms INTEGER, error TEXT,
      payload TEXT NOT NULL CHECK (json_valid(payload))) WITHOUT ROWID
INDEX jobs_account_kind_updated (account_id, kind, updated_at_ms)
INDEX jobs_active (state, updated_at_ms) WHERE state IN ('queued','running','paused')
downloads (job_id → jobs ON DELETE SET NULL, account_id → accounts ON DELETE CASCADE,
           video_id TEXT NOT NULL, track_id → tracks, file_size_bytes INTEGER,
           completed_at_ms INTEGER, PRIMARY KEY (account_id, video_id))
INDEX downloads_account_completed (account_id, completed_at_ms)
manual_inbox (id BLOB PRIMARY KEY, account_id → accounts ON DELETE CASCADE,
              origin_job_id BLOB, origin_index INTEGER, revision INTEGER, payload TEXT,
              updated_at_ms INTEGER, UNIQUE (account_id, origin_job_id, origin_index))
publication_intents (library TEXT, source TEXT, path TEXT, PRIMARY KEY (library, source, path))
```

- **On start**, jobs left `running` become `error: interrupted by restart`, as captured from
  0.X. Queued jobs resume.
- **The import payload stays JSON** (decisions, recovery point), because it is read and written
  whole.
- **`downloads` is the lasting record of what entered the library**, kept beyond the job, so the
  same video is not downloaded twice.

### Personal derived data (cache inside `requiem.db`)

| Table | Key | Bound | Replaces |
| --- | --- | --- | --- |
| `recommendations` | (account, id) | last 30 per account | `recommendations` |
| `generated_playlists` | (account, key) with state and error | one per key | `generated_playlists` |
| `discovery_profile` | account, with a fingerprint of the listens it used | one row | `discovery_personal`, `discovery_identity` |
| `calendar_selection` | account | one row: which shared calendar artists matter to them | `release_calendar`, `release_resolved` |

Each table can be emptied by a maintenance command and is rebuilt on the next request.

## `cache.db`: shared, persistent, rebuildable

```sql
provider_cache (key TEXT PRIMARY KEY,            -- capability + query, as the broker builds it
                provider TEXT, value BLOB,       -- NULL: "nothing found"
                fetched_at_ms INTEGER, expires_at_ms INTEGER, stale_until_ms INTEGER,
                bytes INTEGER) STRICT
INDEX provider_cache_expires (expires_at_ms)
artist_links (artist_mbid TEXT, provider TEXT, external_id TEXT,
              verdict TEXT CHECK (verdict IN ('confirmed','single','tied','unconfirmed')),
              evidence INTEGER, checked_at_ms INTEGER, PRIMARY KEY (artist_mbid, provider))
calendar_releases (provider TEXT, external_id TEXT, artist_mbid TEXT, title TEXT, kind TEXT,
                   date TEXT, credit TEXT, copyright_holder TEXT,
                   status TEXT CHECK (status IN ('confirmed','unconfirmed','reissue')),
                   first_seen_at_ms INTEGER, last_seen_at_ms INTEGER,
                   PRIMARY KEY (provider, external_id))
INDEX calendar_releases_artist_date (artist_mbid, date)
INDEX calendar_releases_date (date)
```

- **Shared by every account.** A key holds only public catalogue data (the broker's `Query`),
  so one answer serves everyone. The calendar refreshes **per artist, once a day**, not per
  person. Each account then selects the artists it listens to (`calendar_selection`).
- **Persistent MusicBrainz cache and degraded mode** (decision of 21-12-2026). After
  `expires_at_ms` an entry is refreshed. If the provider fails or is busy, the stale answer is
  served until `stale_until_ms` (90 days), marked with its age. Inicio never waits for a
  provider.
- **Growth.**
  - Bounded by total `bytes`: 256 MB by default.
  - A daily pass deletes expired entries past `stale_until_ms`, then the least recently fetched
    until under the bound.
  - "Nothing found" lasts 1–7 days, as in the broker.
- **Store calendars keep metadata only.** There are no columns for artwork, previews or store
  links. Their use is a separate authorisation (#51, #89).
- **Identity of store profiles.**
  - `artist_links` stores which store profile matches an MBID, with the evidence: titles shared
    with MusicBrainz and the library.
  - A `tied` or `unconfirmed` link shows nothing.
  - The store mixes homonyms into one profile. A release only the store knows, credited to the
    artist alone, from a copyright holder none of their corroborated releases has, stays
    `unconfirmed` (measured on 21-12-2026, `providers.md`).

## Measurements

`tools/lab/storage_bench.py` (SQLite 3.55, fixed seed) builds both layouts:
- 100,000 listens for two accounts (90 % and 10 %);
- 8,000 tracks by 1,500 artists;
- 5,000 jobs;
- 200 playlists with 30,000 entries.

Each query is timed as the application must run it, median of 7. 0.X decodes JSON in Python.

| Query | 0.X | 1.0 | Plan of 1.0 |
| --- | ---: | ---: | --- |
| Last 50 listens | 193 ms | 0.03 ms | `listens_account_started`, no sort |
| Plays by artist, last 30 days | 220 ms | 6.7 ms | range on `listens_account_started` |
| Profile from the last 5,000 listens | 317 ms | 15 ms | the same index, then `track_artists` |
| Suggestions from playlists not heard this month | 264 ms | 0.01 ms | covering `listens_account_track` (44 ms without it) |
| Last 50 downloads | 0.5 ms (`SCAN downloads`) | 0.02 ms | covering `jobs_account_kind_updated` |
| Duplicate check of one event | 0.01 ms | 0.01 ms | unique key |
| Insert one listen, own transaction | 0.040 ms | 0.068 ms | two indexes more to maintain |

| Size for the same data | 0.X | 1.0 |
| --- | ---: | ---: |
| Whole file | 61.1 MB | 16.8 MB |
| Listens with their three indexes | in `play_events`, as JSON | 12.3 MB |
| Unique key of listens, event id as 16 bytes / as text | | 2.9 MB / about 5 MB |

Writing costs more and reading costs much less. At the 0.X listening threshold (half a song,
at most 4 minutes) an account writes a few hundred listens a day, so 0.03 ms more per listen
does not matter.

## Migration from 0.X

1. **Read only.** Open `requiem.db` (version 1) and `music.db` (version 6) read-only. Any other
   version stops the migration, and nothing is written.
2. **Build** the new `requiem.db` in a temporary file in the same folder, in one transaction.
3. **Accounts.** One per `accounts` row. Every owner form (`u-…`, `nd:u-…`, user name) maps to
   its `accounts.id`. A row whose owner matches no account is reported and not copied.
4. **Listens.**
   - Each `play_events` row is decoded once.
   - The track is created or reused by `(source, source_id)`, and `canonical` becomes
     `resolved_track_id`.
   - The content hash is computed from the stored payload.
5. **Playlists.** The `items` JSON becomes entries in the same order, duplicates included, with
   the same revision and ids.
6. **Preferences.** `recent:` rows go to `recent_playlists`, `track:` rows to
   `track_preferences`, and the rest to `account_settings`.
7. **Jobs.**
   - `downloads.username` (`nd:` + id) maps to the account. Rows still `pending` or `running`
     become `error`, as 0.X does on start.
   - Imports, batches and the inbox keep their payload.
8. **Access.** `oidc_links` is copied and its credential re-encrypted (#77). Sessions are not
   copied: everyone signs in again. A review may decide otherwise.
9. **Not carried over.**
   - The Aurral tables.
   - `outbox`.
   - All caches: `matches`, `recommendations`, `generated_playlists`, `discovery_*`,
     `release_*` and `artist_identities`. They rebuild.
10. **Check before switching.**
    - Count by account and collection.
    - Compare the logical collections of `tests/reference/harness/state.py`, so the captures
      of #74 hold.
    - Run `foreign_key_check`.
    - Only then rename the file into place. The 0.X files stay untouched beside it, for
      rollback.
11. **Idempotent.** A `requiem.db` of version ≥ 1 with a migration record is never migrated
    again.

## Questions for the review

1. **Sessions.** Should they be copied (no new sign-in after the update) or dropped (simpler, and
   the token format changes)?
2. **Shared tracks table.** Tracks are not personal: Ana's YouTube track and Bruno's are one row.
   Their listens and lists stay private. Is that acceptable, or should every row be owned?
3. **Cache bound.** 256 MB for `cache.db` and 90 days of stale service in degraded mode?
4. **Unconfirmed releases.** Should a store release that is `unconfirmed` be hidden, or shown
   marked as unconfirmed?
5. **Listens.** No retention limit, as now?
