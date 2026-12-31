# Storage of 1.0

[Plan index](README.md) · Schema [#76](https://github.com/davalonie/requiem/issues/76) · Server [#75](https://github.com/davalonie/requiem/issues/75) · Imports [#85](https://github.com/davalonie/requiem/issues/85) · Matching [#93](https://github.com/davalonie/requiem/issues/93) · Conversion [#90](https://github.com/davalonie/requiem/issues/90) · Data map [`tests/reference/DATA-MAP.md`](../../tests/reference/DATA-MAP.md)

**Status.** The design was approved in concept on 21-12-2026, with corrections that are included
below.
- **The schema** is `crates/requiem-store/migrations/`. This page explains it, and
  `tools/lab/storage_bench.py` loads the same files.
- **The conversion of 0.X data** (#90) has [its own page](conversion.md). This one states the rules it keeps.

## Principles

1. **One owner key.** Every private row hangs from `accounts.id`, a local integer bound to the
   stable Navidrome user id. 0.X mixes three forms: the bare Navidrome id, `nd:` + id, and the
   user name.
2. **Facts apart from caches.**
   - User data lives in `requiem.db` and is backed up.
   - Public catalogue data from providers lives in `cache.db`. It is shared by every account,
     persists across restarts, can be deleted at any time and is never backed up.
3. **Shared identities, private decisions.** Tracks, recordings, artists, ISRCs and releases are
   public facts with one row each. Everything that says "for me, this is that" belongs to an
   account and a library: matches, rejections, preferences, permissions.
4. **Rows, not documents.**
   - What changes one piece at a time is a row: a listen, a playlist entry, an import position, a
     candidate, a decision.
   - JSON is used only for small evidence that is shown whole.
   - Nothing rewrites a whole document to change one item.
5. **Evidence is kept.** A listen and an import position point to the track exactly as the
   client or the source reported it (`track_reports`), which is never edited.
6. **Every automatic growth has a policy**, in memory and on disk (see *Limits and maintenance*).

## Files and connections

| File | Holds | Backup |
| --- | --- | --- |
| `requiem.db` | accounts, libraries, shared identities, listens, playlists, preferences, matches, jobs, imports | yes, with `credential.key` |
| `cache.db` | provider answers, release calendar, store artist links | no: deleting it only costs requests |

- **Pragmas:** WAL, `foreign_keys=ON`, `busy_timeout=5000`, `synchronous=NORMAL`, and `STRICT`
  tables.
- **One writer** per file. A single connection takes writes from a bounded queue (256 by
  default). When the queue is full the request answers 503 with `Retry-After`, and memory does
  not grow.
- **Readers.** A fixed pool of read-only connections (4 by default) runs on blocking threads.
  A busy database answers 503 after the timeout and never hangs a request.
- **Personal derived data stays in `requiem.db`.** Recommendations, generated playlists and the
  discovery profile must disappear with their account, and SQLite enforces foreign keys only
  inside one file. They are marked as rebuildable below.

## Versions and migrations

- **Versions.** `PRAGMA user_version` holds the version. `schema_migrations` records each step
  with its SHA-256 and date.
- **Checked before any write.** Each file is opened read-only first. Start-up stops, untouched,
  on any of these:
  - a version newer than the binary;
  - a file that is not Requiem's;
  - an applied step whose checksum changed.
- **Each step** runs inside one `BEGIN IMMEDIATE` transaction, with `foreign_key_check` empty
  before commit.
- **A new installation** is built by the same steps from version 0. Opening it again changes
  nothing.

## `requiem.db`

### Accounts, access and libraries (#77)

- **`accounts`.** `navidrome_user_id` is the identity. `username` is refreshed from Navidrome at
  each sign-in, so a rename keeps the account, its history and its lists.
- **`sessions`.** Sessions are invalidated by the move to 1.0 (decision of 21-12-2026): the
  conversion copies none.
- **`oidc_links`** are kept, with the credential re-encrypted.
- **`libraries`.** One row per Navidrome library, with `managed` = 0 when the Navidrome
  installation is external and Requiem does not manage its files.
- **`account_libraries`** says which account may read or owns which library. Permissions are
  checked per account and library, never per track.

### Shared music identities

| Table | One row per | Notes |
| --- | --- | --- |
| `artists` | artist, with an MBID when known | |
| `recordings` | MusicBrainz recording | |
| `recording_isrcs` | (ISRC, recording, source) | Many to many: one ISRC may name several recordings and the reverse. The source is `musicbrainz`, `tag`, `import` or `store`. |
| `recording_artists`, `track_artists` | credited artist with position and role (`main`, `featured`) | Many to many: a collaboration is one row per artist, never a copy of the track. |
| `tracks` | something that can be played: a Navidrome song, a YouTube video, an authorised URL | Shared: two accounts playing one video use one row. `recording_id` with `recording_link` = `reported` or `verified`. |
| `library_tracks` | (library, Navidrome track) | When it was seen and when it disappeared. |
| `track_reports` | distinct report of a track by a client or a source | Immutable, deduplicated by digest. The historical evidence of listens, imports and the inbox. |
| `song_videos` | (library, YouTube video) a saved song came from | Title and artist as its file was tagged (#51). Step 12 fills it from the downloads and imports known by then, and so does the conversion from 0.X. |
| `video_artists` | performer YouTube Music credits on a video, in order | The name and its channel, which says who an artist is better than a name (#51). Public: it names no library. |

- **No global resolution.** 0.X stored `canonical`, a global "this listen was really that
  song". 1.0 has no `resolved_track_id`. Whether a YouTube video is the same song as a file in
  Ana's library is Ana's match for that library.
- **ISRC.**
  - A track keeps the ISRC it carried. A valid shape is required
    (`^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$`).
  - Finding a candidate by ISRC, or copying the ISRC from the origin, does not verify it (#93).
    A different one does not deny it either: [a recording often has several](matching.md).
    The match records whether the ISRC was verified, absent or contradicted. Title, artist,
    duration and version are compared separately.

### Personal matches (#85, #93)

`matches`: for **one account and one library**, this origin is (or is not) that track.

- **Origins.** `track` (a played track), `spotify` (a Spotify track id), `isrc`, `file`, `url`.
- **State.**
  - `verified`: reusable later.
  - `rejected`: this candidate is not that origin.
  - A skip is never stored here. It belongs to one import's decisions, so skipping is not a
    permanent rejection.
- **Method and confidence.** `user`, `recording_mbid`, `isrc`, `metadata` or `fingerprint`, with
  a confidence from 0 to 1 and the evidence compared as JSON.
- **Provenance.** Which import, listen or manual action decided it.
- **Correction.** A new row supersedes the old one (`superseded_by`). The history stays until
  the account forgets it.
- **Forgetting.** Deleting the chain of an origin. The next import asks again.
- **Revalidation.** A remembered match is revalidated before reuse: source, permissions,
  availability, duration and version. `revalidated_at_ms` records when.

### Listening (#80)

`listens`:
- **Who and what.** `account_id`; `event_id` (the client's UUID, 16 bytes); `track_id` (the
  shared track); `report_id` (the evidence as reported). For a Navidrome song,
  `resolved_report_id` (migration 4) holds the same song as that person's library described it
  when the play arrived (`getSong`, and the artists' MusicBrainz ids). Summaries read it when it
  exists, as 0.X read its canonical track. A song gone from the library leaves it empty and
  the play still counts. Maintenance keeps any report a listen resolves to.
- **Two dates.** `played_at_ms`, when it started playing, comes from the client.
  `received_at_ms` is when the server accepted it.
- **Duplicates.** The same event id in two accounts is two listens: the unique key starts with
  the account. A retried event with the same content counts once, and different content under
  the same id answers 409. `content_hash` compares the canonical form, and #90 computes it from
  the 0.X payload, so a phone retrying after the update is recognised.
- **Retention.** History is unlimited by default (decision of 21-12-2026). Each person can export
  it and delete it, in whole or by range. Deleting an account deletes its listens.

### Playlists (#79)

- **`playlists`** have a public 16-byte id, a revision and the owner account.
- **`playlist_entries`** keep `position` (the order), `entry_id`, the shared track and the
  track as this account reported it (`report_id`). The same track repeated has two entries. A write carries the revision it read: stale answers 409, as in 0.X.
- **`playlist_members`** (migration 14): the other people who have a shared playlist. When the owner account leaves,
  the playlist passes to whoever joined first.
- **`shared_songs`** (migration 14): the Navidrome id each person has for a song somebody shared, once Navidrome
  confirmed it. A row naming the same id twice is the person whose song it is; no row means the song is not known to
  be in that library.
- **`playlist_claims`** (migration 14): who added each library song of a shared playlist. It is what they say: only a
  person who has the song can give it to the others, and only in the playlists where they added it.
- **`playlist_covers`**: an image of at most 2 MiB, owner-checked on read. Deleting a mixed
  playlist, or a Navidrome playlist through the library, deletes its cover.
- **`chosen_artist_photos`** (migration 13, #95): the photo an account chose for an artist, by the
  artist's name, in two sizes of at most 1 MiB. `channel_id` says which YouTube Music page it comes
  from, if any. It is the person's data, so it is here and not in `cache.db`.

### Preferences

- **`recent_playlists`**: at most 20 per account. Each keeps the name and cover id it had when
  it was played (`cover_art`, migration 5). Reading a recent mixed or generated playlist takes
  its current name and artwork, and one deleted since is not offered.
- **`track_preferences`**: tracks outside Navidrome, at most 5,000 per account. Each row keeps
  the shared track and the account's own report (`report_id`): the shared `tracks` row holds
  what the first reporter sent, so showing it to others would let one account rename another's
  favourites. Migration 0003 gave existing rows a report copied from their track. Navidrome
  favourites and ratings stay in Navidrome.
- **`account_settings`**: one JSON value per key, e.g. home settings or the import client id.

### Jobs and imports (#85)

- **`jobs`.** The header of every job: kind, state, dates, error and revision. Listing, counting
  active jobs and finding unfinished ones at start never read a payload.
- **`imports`.** The header of an import: source kind and reference, batch and target playlist.
  `origin_complete` is NULL when the source cannot tell whether it gave every item, and
  `origin_total` is what it declared.
  - Since migration 7 it also holds what the import's worker needs to resume: the Navidrome
    playlist it fills (`playlist_ref`), the songs that playlist had when the import last wrote
    it (`playlist_base`), whether a creation was asked and not answered (`create_intent`), the
    phase, what the source said about itself (`source_info`) and the measured stage timings.
- **`import_positions`.** One row per position of the source, in order. Repeats keep their own
  position, even when they share a file.
  - Each row carries the reported item (`report_id`), the item exactly as the source gave it
    (`source_track`, with performers, album artist and track details), the origin's stable
    item id and the state.
  - States, as the web shows them (migration 7): `pending`, `searching`, `downloading`,
    `indexing`, `ready`, `review`, `not_found`, `search_failed`, `download_failed`, `skipped`,
    `source_unavailable`.
  - Each row also has the library song (`track_id`), the chosen recording
    (`selected_track_id`), the decision (`confirmed`, `skipped`), the outcome (`downloaded`,
    `existing`), the reason, the review order, the review details 0.X showed (`detail`) and its
    own revision.
  - A recording confirmed for a reported item is used again when the same person imports that
    item later, found through a partial index on `report_id` of the confirmed rows.
  - **Why migration 7.** The design reviewed in #76 had no destination playlist and fewer
    states than the web distinguishes. Porting 0.X's worker needed both, so migration 7
    replaces the import tables (refusing to run if any import row exists, which no release
    has written) and keeps every index and trigger.
- **`import_candidates`.** The ranked candidates of a position, with score and evidence.
- **`import_decisions`.** Each choice as a row: accept, reject, skip, download or undo, with who
  decided (`user`, `rule`, `remembered`). Choices are stored even when nothing can run them
  yet (#49).
- **`import_progress`.** The count per state, kept by triggers in the same transaction. Progress
  is read without touching the positions, and the detail is paged.
- **`downloads`.** What entered a library, kept beyond the job, so the same video is not
  downloaded twice.
- **`inbox_items`** and **`publication_intents`.** The manual inbox, and the journal of the
  shared song store (#18). An inbox item keeps the origin's name and id after the import is
  deleted, as 0.X did. Since migration 9 it also keeps the marker written into the owner's
  uploaded MP3 and the library it went to; its publication is recorded under the source
  `manual:<id>`.
- **`import_batches`** and **`import_batch_playlists`** (migration 8). A batch is an
  `import_batch` job: the proposal is `queued`, then `running`, `paused` or `done`. The header
  keeps the source (`zip`, `spotify`) and why it paused (`user`, `session`, `busy`). Each
  playlist keeps its name, count, note, whether the person already had one so named, its state
  (`idle`, `waiting`, `running`, `started`, `skipped`, `failed`) and the public id of the import
  it became. Its source is stored only until it starts or is left out.
- **At start**, a running playlist import becomes `paused` in phase `interrupted`, with its
  revision unchanged, so «Continuar» resumes it. A batch keeps its state. Other jobs left `running` become
  `error: interrupted by restart`, as captured from 0.X. Queued jobs resume.

### Personal derived data

| Table | Bound | Rebuilt from |
| --- | --- | --- |
| `recommendations` | last 30 per account | listens and providers |
| `generated_playlists` and `generated_entries` | one per key | listens and providers |
| `home_state` | one per account | the last update |
| `discovery_profiles` | one per account, with the fingerprint of the listens used | listens |
| `calendar_artists` | the artists an account follows, with a weight: 1 or more for listened ones, less for similar ones | listens |
| `calendar_state` | when an account's calendar was prepared, and which releases it already has (migration 11) | listens and library |

- **Inicio's lists (#88).** Migration 10 rebuilt `generated_playlists` and `generated_entries`,
  which no code had written: a list may be `inactive` (the weekly list not yet activated) or
  `empty`, and has its place on Inicio (`shelf`). An entry keeps its id, the report it is
  shown with, the provider's cover of an external song and the proposal it answers, so the
  next update reuses it. `home_state` keeps each account's last update: when, its error, the
  profile's state, the weekly list's counts, whether a listen existed and the artists row.
  The migration stops if either old table holds a row.
- **`discovery_profiles`** is not written yet: the profile is rebuilt on each update from the
  listens and the cached provider answers.

### Housekeeping

- **`migration_issues`.** Rows that a conversion (#90) could not attach to an account. They are
  never dropped. The new generation is not activated while any is open. An administrator
  attaches each row to an account, or explicitly discards it.
- **`maintenance_runs`.** The last run of each maintenance task and how many rows it removed.

## `cache.db`

| Table | What | Key |
| --- | --- | --- |
| `provider_answers` | the broker's answers, by capability and query | the broker's `cache_key` |
| `releases` | one release, whatever the number of artists, with its songs and the address of its cover | `public_id`, the id clients use; `release_group_mbid` when MusicBrainz has it |
| `release_artists` | credited artists of a release, by MBID, with role | many to many: a collaboration appears once |
| `release_sources` | what each provider says: title, date, kind, credit, ℗ holder and signals | provider, storefront, external id |
| `artist_links` | which store profile is an artist, with the evidence | MBID, provider, storefront, profile |
| `calendar_refresh` | when each artist is refreshed next | MBID |
| `artist_portraits` | who the artist of some songs is, or that it is unknown; also that a video credits nobody | a digest of the name and some titles, of the name and the channel, or of the video: no library or account is named |
| `artist_photos` | an artist's photo in two sizes, with where it comes from and, when free, author and licence; or that there is none | `youtube:<channel>` or `musicbrainz:<MBID>` |

- **Shared updates.** The calendar is refreshed **per artist, once a day**, not per person. Each
  account reads the releases of the artists in its `calendar_artists`.
- **Providers.** iTunes is the main one (adopted on 22-12-2026, see
  [providers.md](providers.md#decision-per-capability)), MusicBrainz the cross-check, and YouTube
  Music corroborates what only the store knows and gives covers.
- **Cache step 2 (#89)** created the three release tables again before any code had written them.
  It adds `public_id`, `match_key` (the title without credits or edition marks, which joins
  sources), `credit`, `corroborated`, `tracks` and `cover`.
- **Cache step 5 (#95)** forgets every «no photo», because it was also said of artists whose page
  has another name. `artist_portraits` gains `found_at_ms`, for the lists that are open, and
  `commons_left`: YouTube Music has no photo and Wikimedia is still to be asked.
- **One row per release.** A refresh finds the row by any of its sources, or by the same title and
  day crediting its artist, and joins the rows two artists' refreshes made apart.
- **Status of a release.** It is computed from its signals and can be recomputed at any time:
  - **Signals:** confirmed by another source; profile linked to the MBID; credit; ℗ holder seen
    among the artist's corroborated releases; date agreement.
  - **The ℗ holder** is a confidence signal and never the only reason to hide anything.
  - **`unconfirmed`** releases are hidden by default (decision of 21-12-2026).
  - **`reissue`** records keep their original date.
- **Degraded mode.**
  - After `expires_at_ms` an entry is refreshed.
  - If the provider fails or is busy, the old answer is served, marked with its age, until
    `stale_until_ms`. The window depends on the provider and the kind of data, up to 90 days
    (table below).
  - Inicio never waits for a provider.
- **No store material.** No column holds a store's artwork, previews or links (#89).
  `releases.cover` is the address of a cover in Cover Art Archive or YouTube Music. The only images
  are the photos of `artist_photos` (#51): the artist's own on YouTube Music, or one of Wikimedia
  Commons with a free licence. The 3,000 used last are kept, about 55 KB each, and they are the
  first to go when the file is too large.

| Data | Fresh for | Served stale up to |
| --- | --- | --- |
| Artist identity, details and recordings (MusicBrainz) | 30 days | 90 days |
| Recording details (ListenBrainz) | 30 days | 90 days |
| Similar artists | 7 days | 30 days |
| Radio candidates | 6 hours | 1 day |
| Release calendar | 1 day | 14 days: an old calendar misleads |
| Covers, photos | 30 days | 90 days |
| No photo, or artist not identified | 14 days | not served stale |
| Wikimedia photo while YouTube Music did not answer | 6 hours | 90 days |
| "Nothing found" | 1 to 7 days | not served stale |

## Limits and maintenance

The server sets disk and SQLite memory budgets independently through `requiem_store::Config`.
The two databases each have a bounded write queue and a separate read queue of the same
capacity. Each reader has its own connection. Dropping a pending read can skip work that
has not begun. Accepted writes drain on shutdown even after a client disconnects. Transactions
roll back on errors and panics. SQLite's heap limit is process-wide and can only be lowered
during a process lifetime. The broker and import limits below are separate integration targets.

Maintenance runs hourly. The disk target applies to live pages of the main cache file, including
indexes. Expired answers go first, then least recently used answers. If catalogue rows alone
exceed the budget, evict the oldest releases, artist links and refresh schedules in that order.
Incremental vacuum returns free pages. The schema, temporary WAL and space between passes
can exceed the target. Weekly collection preserves tracks referenced by facts or library rows.

| Bound | Default |
| --- | --- |
| `cache.db` on disk | 256 MB |
| SQLite page cache per connection (`cache_size`) | 8 MiB |
| SQLite heap of the whole process (`hard_heap_limit`) | 96 MiB |
| Broker answers kept in memory | 2,000 entries and 16 MiB |
| Writer queue | 256 writes |
| Read connections | 4 |
| Jobs running at once | per kind, as #85 measures |
| Import detail page | 200 positions |

| Table | What grows it | Policy |
| --- | --- | --- |
| `sessions` | sign-ins | expired rows removed hourly |
| `listens`, `track_reports` | listening | unlimited; export and delete on request. Reports no row points to are removed weekly |
| `tracks`, `artists`, `recordings` | new songs | rows no fact points to are removed weekly |
| `library_tracks` | scans | rows gone for 30 days are removed |
| `song_videos` | saved songs | kept with the library |
| `video_artists` | saved and heard songs | of videos in no `song_videos` and no play, removed weekly |
| `matches` | decisions | kept until the account forgets them. Superseded rows beyond the last 5 per origin are removed |
| `jobs`, `imports` and their positions, candidates and decisions | jobs | finished jobs removed after 90 days. `downloads` stays |
| `recommendations` | discovery | last 30 per account |
| `recent_playlists`, `track_preferences` | use | recents evict the oldest beyond 20 per account. A new track preference beyond 5,000 is refused. Existing preferences can be updated |
| `migration_issues` | a conversion | until resolved; resolved rows removed after 90 days |
| `provider_answers` | provider requests | past `stale_until_ms` removed daily, then the least recently used until under 256 MB |
| `releases` and their sources | the calendar | not seen in any source for 1 year, and older than 2 years, removed |

## Measurements

`tools/lab/storage_bench.py` builds both layouts with the same data and a fixed seed, on
SQLite 3.55:
- 100,000 listens for two accounts;
- 8,000 tracks;
- 200 playlists with 30,598 entries;
- 5,000 jobs: 4,000 downloads and 1,000 imports with 60,922 positions in total.

The 0.X side uses its real DDL and import payload fields; the 1.0 side loads the migration
files. **Each result is checked equal on both sides before anything is timed.** Times are the
median of 7 runs.

| Query | Result | 0.X | 1.0 |
| --- | --- | ---: | ---: |
| Last 50 listens by play time | 50 ids | 1,896 ms | 0.17 ms |
| Plays by artist, last 30 days | 302 artists | 1,481 ms | 5.6 ms |
| Profile from the last 5,000 listens | 475 artists | 1,793 ms | 17.5 ms |
| Playlist tracks not heard this month | 6,573 tracks | 1,961 ms | 28.2 ms |
| Last 50 downloads | 50 ids | 0.45 ms | 0.12 ms |
| Active jobs of an account | 143 | 197 ms | 0.04 ms |
| First 50 positions waiting for review, 400-position import | 50 rows | 2.35 ms | 0.07 ms |
| Progress of that import | 4 states | 1.70 ms | 0.005 ms |
| Duplicate check of one event | true | 0.009 ms | 0.016 ms |
| Save one review decision in that import | | 4.33 ms, 207 KB serialized | 0.025 ms, two rows |
| Insert one listen, own transaction | | 0.038 ms | 0.104 ms |

| Size | 0.X | 1.0 |
| --- | ---: | ---: |
| Whole file | 92.7 MB | 29.4 MB |


- **Size.** Migration 2 adds indexes for reverse references during maintenance. In this sample they raised total size from 25.0 to 29.4 MB.
- **Order of listens.** 0.X orders "recent" by the time the server received a listen, because
  its play time lives only inside the JSON. Ordering by play time costs it a full decode. 1.0
  stores both dates.
- **Writing.** Inserting a listen costs more, because the indexes and the evidence
  link are kept. At a few hundred listens per account a day, that is a few milliseconds.

## Migration from 0.X

`requiem-convert` (#90) is its own program, run apart from the server. [Its guide](conversion.md)
has the steps, the options and what happens when going back. These are the rules it keeps:

1. **The origin is read only, and both versions are checked.** `requiem.db` version 1 and
   `music.db` version 6, plus their optional tables. The files are copied and only the copy is opened.
   Any other version, or an unknown table, stops it before anything is converted.
2. **Accounts.** Each 0.X account becomes one account. An installation with an external Navidrome has no
   `accounts` rows: its people are read from the sessions, the OIDC links and the Navidrome ids
   that own rows. A name 0.X no longer knows is the id until the person signs in.
3. **Owners.** Every form (`u-…`, `nd:u-…`, the user name) is resolved against the Navidrome id. A name
   that no longer exists is matched to the account that held it, from the sessions and OIDC links. A row
   whose owner cannot be resolved goes to `migration_issues` whole. It is never dropped.
4. **Listens.** Each one keeps its event id. `played_at` is the 0.X `started_at` and `received_at` the 0.X
   `created`. The reported track becomes a `track_report`, and `canonical` the listen's
   `resolved_report_id`, as when the server receives one.
5. **Playlists.** Same order, duplicates, revisions and ids.
6. **Preferences.** `recent:` and `track:` go to their tables, and the rest to `account_settings`.
7. **Jobs.** Imports are split into positions and candidates; a choice is part of its position.
   Interrupted jobs end as 0.X ends them on start: a download is an `error`, an import is `paused`.
   A finished import's 90 days count from the conversion, because 0.X kept them for ever.
8. **Access.** Sessions are not copied. OIDC links are kept with their credential as it was sealed,
   after checking that the key opens it.
9. **Not carried over.** Aurral tables and every cache. They rebuild.
10. **Activation.** It happens only after these checks:
    - every row of every account compared by content on both sides;
    - `integrity_check` and `foreign_key_check`;
    - no open row in `migration_issues`;
    - the 0.X files did not change meanwhile.

    The 0.X files stay untouched, and their copy stays beside the new ones.
