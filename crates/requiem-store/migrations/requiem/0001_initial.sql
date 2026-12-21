-- requiem.db, version 1: the facts of an installation. Backed up together with credential.key.
-- Design and rules: docs/multiplatform/storage.md (#76). Every private row hangs from accounts.id.

-- Accounts and access (#77) --------------------------------------------------------------------------

CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    navidrome_user_id TEXT NOT NULL UNIQUE,          -- stable identity, also for external Navidrome
    username TEXT NOT NULL COLLATE NOCASE UNIQUE,    -- refreshed from Navidrome: a rename keeps the account
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    state TEXT NOT NULL CHECK (state IN ('active', 'disabled')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE sessions (
    id BLOB PRIMARY KEY CHECK (length(id) = 32),     -- SHA-256 of the bearer token
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    credential BLOB NOT NULL,                        -- encrypted Subsonic credential
    credential_version INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX sessions_account ON sessions (account_id);
CREATE INDEX sessions_expiry ON sessions (expires_at_ms);

CREATE TABLE oidc_links (
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    account_id INTEGER NOT NULL UNIQUE REFERENCES accounts (id) ON DELETE CASCADE,
    credential BLOB NOT NULL,
    credential_version INTEGER NOT NULL,
    PRIMARY KEY (issuer, subject)
) STRICT, WITHOUT ROWID;

CREATE TABLE setup_claim (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    username TEXT NOT NULL COLLATE NOCASE,
    created_at_ms INTEGER NOT NULL
) STRICT;

-- Libraries and permissions: managed by Requiem or an external Navidrome -----------------------------

CREATE TABLE libraries (
    id INTEGER PRIMARY KEY,
    navidrome_library_id INTEGER NOT NULL UNIQUE,
    name TEXT NOT NULL,
    managed INTEGER NOT NULL CHECK (managed IN (0, 1))
) STRICT;

CREATE TABLE account_libraries (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    access TEXT NOT NULL CHECK (access IN ('owner', 'read')),
    PRIMARY KEY (account_id, library_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX account_libraries_library ON account_libraries (library_id);

-- Shared music identities: public catalogue facts, no account ------------------------------------

CREATE TABLE artists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    mbid TEXT UNIQUE CHECK (mbid IS NULL OR length(mbid) = 36)
) STRICT;
CREATE INDEX artists_name ON artists (name COLLATE NOCASE);

CREATE TABLE recordings (
    id INTEGER PRIMARY KEY,
    mbid TEXT UNIQUE CHECK (mbid IS NULL OR length(mbid) = 36),
    title TEXT,
    length_ms INTEGER
) STRICT;

-- An ISRC may name several recordings and a recording may have several ISRCs.
CREATE TABLE recording_isrcs (
    isrc TEXT NOT NULL CHECK (isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    recording_id INTEGER NOT NULL REFERENCES recordings (id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('musicbrainz', 'tag', 'import', 'store')),
    PRIMARY KEY (isrc, recording_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX recording_isrcs_recording ON recording_isrcs (recording_id);

CREATE TABLE recording_artists (
    recording_id INTEGER NOT NULL REFERENCES recordings (id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists (id),
    position INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('main', 'featured')),
    PRIMARY KEY (recording_id, artist_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX recording_artists_artist ON recording_artists (artist_id);

-- Something that can be played. Shared: two accounts that play one video use one row. Whether it is
-- the same song as a library file is a personal match (`matches`), never a column here.
CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    source TEXT NOT NULL CHECK (source IN ('navidrome', 'youtube', 'authorized_http')),
    source_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist_credit TEXT NOT NULL,
    album TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER,
    isrc TEXT CHECK (isrc IS NULL OR isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    recording_id INTEGER REFERENCES recordings (id) ON DELETE SET NULL,
    recording_link TEXT NOT NULL DEFAULT 'none' CHECK (recording_link IN ('none', 'reported', 'verified')),
    first_seen_at_ms INTEGER NOT NULL,
    UNIQUE (source, source_id)
) STRICT;
CREATE INDEX tracks_recording ON tracks (recording_id) WHERE recording_id IS NOT NULL;
CREATE INDEX tracks_isrc ON tracks (isrc) WHERE isrc IS NOT NULL;

CREATE TABLE track_artists (
    track_id INTEGER NOT NULL REFERENCES tracks (id) ON DELETE CASCADE,
    artist_id INTEGER NOT NULL REFERENCES artists (id),
    position INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('main', 'featured')),
    PRIMARY KEY (track_id, artist_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX track_artists_artist ON track_artists (artist_id);

-- Which Navidrome library holds a Navidrome track, and since when.
CREATE TABLE library_tracks (
    library_id INTEGER NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks (id) ON DELETE CASCADE,
    seen_at_ms INTEGER NOT NULL,
    gone_at_ms INTEGER,
    PRIMARY KEY (library_id, track_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX library_tracks_track ON library_tracks (track_id);

-- The track exactly as a client reported it, never edited: the historical evidence of a listen or an
-- import even after the shared track is corrected. Deduplicated by digest.
CREATE TABLE track_reports (
    id INTEGER PRIMARY KEY,
    digest BLOB NOT NULL UNIQUE CHECK (length(digest) = 16),
    source TEXT NOT NULL,
    source_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist_credit TEXT NOT NULL,
    album TEXT NOT NULL,
    duration_ms INTEGER,
    isrc TEXT,
    recording_mbid TEXT,
    artist_mbids TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(artist_mbids))
) STRICT;

-- Personal matches (#85, #93) ----------------------------------------------------------------------

-- "For this account and library, this origin is that track." Verified or rejected, with method,
-- confidence, evidence and provenance. A correction supersedes the row and keeps it as history;
-- forgetting deletes the chain. A skip is not stored here: it is a decision of one import only.
CREATE TABLE matches (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    library_id INTEGER REFERENCES libraries (id) ON DELETE CASCADE,
    origin_kind TEXT NOT NULL CHECK (origin_kind IN ('track', 'spotify', 'isrc', 'file', 'url')),
    origin_id TEXT NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    state TEXT NOT NULL CHECK (state IN ('verified', 'rejected')),
    method TEXT NOT NULL CHECK (method IN ('user', 'recording_mbid', 'isrc', 'metadata', 'fingerprint')),
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    evidence TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(evidence)),
    provenance TEXT NOT NULL,                        -- e.g. "import:<job>", "listen", "manual"
    decided_at_ms INTEGER NOT NULL,
    revalidated_at_ms INTEGER,
    superseded_by INTEGER REFERENCES matches (id) ON DELETE CASCADE
) STRICT;
CREATE UNIQUE INDEX matches_current ON matches (account_id, ifnull(library_id, 0), origin_kind, origin_id, track_id)
    WHERE superseded_by IS NULL;
CREATE INDEX matches_origin ON matches (account_id, origin_kind, origin_id) WHERE superseded_by IS NULL;
CREATE INDEX matches_track ON matches (track_id);

-- Listening (#80) ---------------------------------------------------------------------------------

CREATE TABLE listens (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    event_id BLOB NOT NULL CHECK (length(event_id) = 16),  -- the client's UUID
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    report_id INTEGER NOT NULL REFERENCES track_reports (id),
    played_at_ms INTEGER NOT NULL,                   -- when it started playing, from the client
    received_at_ms INTEGER NOT NULL,                 -- when the server accepted it
    listened_ms INTEGER NOT NULL CHECK (listened_ms >= 0),
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 16),
    UNIQUE (account_id, event_id)
) STRICT;
CREATE INDEX listens_account_played ON listens (account_id, played_at_ms);
CREATE INDEX listens_account_track ON listens (account_id, track_id, played_at_ms);

-- Playlists (#79) ---------------------------------------------------------------------------------

CREATE TABLE playlists (
    id INTEGER PRIMARY KEY,
    public_id BLOB NOT NULL UNIQUE CHECK (length(public_id) = 16),
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX playlists_account ON playlists (account_id);

CREATE TABLE playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    entry_id BLOB NOT NULL CHECK (length(entry_id) = 16),
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    PRIMARY KEY (playlist_id, position),
    UNIQUE (playlist_id, entry_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX playlist_entries_track ON playlist_entries (track_id);

CREATE TABLE playlist_covers (
    kind TEXT NOT NULL CHECK (kind IN ('local', 'mixed')),
    playlist_ref TEXT NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    token BLOB NOT NULL UNIQUE,
    image BLOB NOT NULL CHECK (length(image) <= 2097152),
    PRIMARY KEY (kind, playlist_ref)
) STRICT, WITHOUT ROWID;

-- Preferences -------------------------------------------------------------------------------------

CREATE TABLE recent_playlists (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('local', 'mixed', 'generated')),
    ref TEXT NOT NULL,
    name TEXT NOT NULL,
    played_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, kind, ref)
) STRICT, WITHOUT ROWID;
CREATE INDEX recent_playlists_played ON recent_playlists (account_id, played_at_ms);

CREATE TABLE track_preferences (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    favorite INTEGER NOT NULL CHECK (favorite IN (0, 1)),
    rating INTEGER NOT NULL CHECK (rating BETWEEN 0 AND 5),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, track_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX track_preferences_updated ON track_preferences (account_id, updated_at_ms);

CREATE TABLE account_settings (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value TEXT NOT NULL CHECK (json_valid(value)),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, key)
) STRICT, WITHOUT ROWID;

-- Jobs (#85) --------------------------------------------------------------------------------------

CREATE TABLE jobs (
    id INTEGER PRIMARY KEY,
    public_id BLOB NOT NULL UNIQUE CHECK (length(public_id) = 16),
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('download', 'playlist_import', 'import_batch', 'manual_inbox')),
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'paused', 'review', 'done', 'error', 'cancelled')),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    error TEXT,
    revision INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX jobs_account_kind_created ON jobs (account_id, kind, created_at_ms);
CREATE INDEX jobs_active ON jobs (state, updated_at_ms) WHERE state IN ('queued', 'running', 'paused', 'review');
CREATE INDEX jobs_finished ON jobs (finished_at_ms) WHERE finished_at_ms IS NOT NULL;

-- The header of an import. Positions, candidates and decisions are rows, written one at a time.
CREATE TABLE imports (
    job_id INTEGER PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    batch_job_id INTEGER REFERENCES jobs (id) ON DELETE SET NULL,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('spotify', 'file', 'url', 'youtube')),
    source_ref TEXT NOT NULL,                        -- the source playlist id, URL or file name
    source_name TEXT NOT NULL,
    origin_complete INTEGER CHECK (origin_complete IN (0, 1)),  -- NULL: the source cannot tell
    origin_total INTEGER,                            -- what the source declared, when it does
    target_playlist_id INTEGER REFERENCES playlists (id) ON DELETE SET NULL
) STRICT;
CREATE INDEX imports_batch ON imports (batch_job_id) WHERE batch_job_id IS NOT NULL;

CREATE TABLE import_positions (
    job_id INTEGER NOT NULL REFERENCES imports (job_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,                       -- order of the source; repeats keep their own position
    report_id INTEGER NOT NULL REFERENCES track_reports (id),  -- the item as the source gave it
    source_item_id TEXT,                             -- stable id at the origin (Spotify track id…)
    state TEXT NOT NULL CHECK (state IN ('pending', 'no_match', 'review', 'matched', 'skipped',
                                         'downloading', 'download_failed', 'indexing', 'ready')),
    track_id INTEGER REFERENCES tracks (id),
    match_id INTEGER REFERENCES matches (id) ON DELETE SET NULL,
    error TEXT,
    revision INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (job_id, position)
) STRICT, WITHOUT ROWID;
CREATE INDEX import_positions_state ON import_positions (job_id, state);

CREATE TABLE import_candidates (
    job_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    rank INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    score REAL NOT NULL,
    evidence TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(evidence)),
    PRIMARY KEY (job_id, position, rank),
    FOREIGN KEY (job_id, position) REFERENCES import_positions (job_id, position) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE TABLE import_decisions (
    id INTEGER PRIMARY KEY,
    job_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('accept', 'reject', 'skip', 'download', 'undo')),
    candidate_rank INTEGER,
    decided_by TEXT NOT NULL CHECK (decided_by IN ('user', 'rule', 'remembered')),
    decided_at_ms INTEGER NOT NULL,
    FOREIGN KEY (job_id, position) REFERENCES import_positions (job_id, position) ON DELETE CASCADE
) STRICT;
CREATE INDEX import_decisions_position ON import_decisions (job_id, position);

-- Progress per state, kept by triggers: listing or counting never reads the positions.
CREATE TABLE import_progress (
    job_id INTEGER NOT NULL REFERENCES imports (job_id) ON DELETE CASCADE,
    state TEXT NOT NULL,
    count INTEGER NOT NULL CHECK (count >= 0),
    PRIMARY KEY (job_id, state)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER import_positions_insert AFTER INSERT ON import_positions BEGIN
    INSERT INTO import_progress (job_id, state, count) VALUES (new.job_id, new.state, 1)
        ON CONFLICT (job_id, state) DO UPDATE SET count = count + 1;
END;
CREATE TRIGGER import_positions_state AFTER UPDATE OF state ON import_positions
    WHEN old.state IS NOT new.state BEGIN
    UPDATE import_progress SET count = count - 1 WHERE job_id = old.job_id AND state = old.state;
    INSERT INTO import_progress (job_id, state, count) VALUES (new.job_id, new.state, 1)
        ON CONFLICT (job_id, state) DO UPDATE SET count = count + 1;
END;
CREATE TRIGGER import_positions_delete AFTER DELETE ON import_positions BEGIN
    UPDATE import_progress SET count = count - 1 WHERE job_id = old.job_id AND state = old.state;
END;

-- What entered a library: kept beyond the job, so the same video is not downloaded twice.
CREATE TABLE downloads (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    job_id INTEGER REFERENCES jobs (id) ON DELETE SET NULL,
    library_id INTEGER REFERENCES libraries (id) ON DELETE SET NULL,
    video_id TEXT NOT NULL,
    track_id INTEGER REFERENCES tracks (id),
    file_size_bytes INTEGER,
    completed_at_ms INTEGER
) STRICT;
CREATE INDEX downloads_account_video ON downloads (account_id, video_id);
CREATE INDEX downloads_account_completed ON downloads (account_id, completed_at_ms);

CREATE TABLE inbox_items (
    id INTEGER PRIMARY KEY,
    public_id BLOB NOT NULL UNIQUE CHECK (length(public_id) = 16),
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    origin_job_id INTEGER REFERENCES imports (job_id) ON DELETE SET NULL,
    origin_position INTEGER,
    report_id INTEGER NOT NULL REFERENCES track_reports (id),
    state TEXT NOT NULL CHECK (state IN ('pending', 'converting', 'ready', 'failed', 'discarded')),
    revision INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (account_id, origin_job_id, origin_position)
) STRICT;

CREATE TABLE publication_intents (
    library_id INTEGER NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    path TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (library_id, source, path)
) STRICT, WITHOUT ROWID;

-- Personal derived data: rebuildable, bounded, gone with the account ---------------------------------

CREATE TABLE recommendations (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    value TEXT NOT NULL CHECK (json_valid(value))
) STRICT;
CREATE INDEX recommendations_account ON recommendations (account_id, created_at_ms);

CREATE TABLE generated_playlists (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('building', 'ready', 'error')),
    error TEXT,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE generated_entries (
    account_id INTEGER NOT NULL,
    key TEXT NOT NULL,
    position INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    PRIMARY KEY (account_id, key, position),
    FOREIGN KEY (account_id, key) REFERENCES generated_playlists (account_id, key) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE TABLE discovery_profiles (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    fingerprint BLOB NOT NULL,                       -- of the listens it was built from
    value TEXT NOT NULL CHECK (json_valid(value)),
    updated_at_ms INTEGER NOT NULL
) STRICT;

-- Which shared calendar artists matter to an account (cache.db holds the calendar).
CREATE TABLE calendar_artists (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    artist_mbid TEXT NOT NULL CHECK (length(artist_mbid) = 36),
    weight REAL NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, artist_mbid)
) STRICT, WITHOUT ROWID;

-- Housekeeping ------------------------------------------------------------------------------------

-- Rows a conversion (#90) could not attach to an account. Never dropped silently: the new generation
-- is not activated while any row is unresolved.
CREATE TABLE migration_issues (
    id INTEGER PRIMARY KEY,
    source_file TEXT NOT NULL,
    source_table TEXT NOT NULL,
    owner_form TEXT NOT NULL,                        -- the owner as 0.X wrote it
    row TEXT NOT NULL CHECK (json_valid(row)),
    reason TEXT NOT NULL,
    resolved_at_ms INTEGER,
    resolution TEXT CHECK (resolution IN ('attached', 'discarded_by_admin'))
) STRICT;
CREATE INDEX migration_issues_open ON migration_issues (id) WHERE resolved_at_ms IS NULL;

CREATE TABLE maintenance_runs (
    task TEXT PRIMARY KEY,
    last_run_at_ms INTEGER NOT NULL,
    rows_removed INTEGER NOT NULL
) STRICT;
