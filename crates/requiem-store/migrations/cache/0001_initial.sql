-- cache.db, version 1: public catalogue data from providers, shared by every account, persistent and
-- rebuildable. Never backed up and never migrated: deleting the file only costs requests.
-- Design: docs/multiplatform/storage.md (#76, #86, #89). No account id fits anywhere in here.

-- The broker's answers by capability and query (requiem-providers `Query::cache_key`).
CREATE TABLE provider_answers (
    key TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    capability TEXT NOT NULL,
    value BLOB,                                      -- NULL: the provider answered "nothing found"
    fetched_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,                  -- refresh after this
    stale_until_ms INTEGER NOT NULL,                 -- serve marked as stale until this, if the provider fails
    used_at_ms INTEGER NOT NULL,
    bytes INTEGER NOT NULL
) STRICT;
CREATE INDEX provider_answers_stale ON provider_answers (stale_until_ms);
CREATE INDEX provider_answers_used ON provider_answers (used_at_ms);

-- Release calendar (#89). A release is one row whatever the number of credited artists: a
-- collaboration is not duplicated per artist.
CREATE TABLE releases (
    id INTEGER PRIMARY KEY,
    release_group_mbid TEXT UNIQUE CHECK (release_group_mbid IS NULL OR length(release_group_mbid) = 36),
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('album', 'ep', 'single', 'other')),
    date TEXT,                                       -- YYYY, YYYY-MM or YYYY-MM-DD: the original date
    status TEXT NOT NULL CHECK (status IN ('confirmed', 'unconfirmed', 'reissue')),
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    first_seen_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX releases_date ON releases (date);

CREATE TABLE release_artists (
    release_id INTEGER NOT NULL REFERENCES releases (id) ON DELETE CASCADE,
    artist_mbid TEXT NOT NULL CHECK (length(artist_mbid) = 36),
    position INTEGER NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('main', 'featured')),
    PRIMARY KEY (release_id, artist_mbid)
) STRICT, WITHOUT ROWID;
CREATE INDEX release_artists_artist ON release_artists (artist_mbid, release_id);

-- What each source says about a release. Signals are kept so the status can be recomputed.
CREATE TABLE release_sources (
    provider TEXT NOT NULL CHECK (provider IN ('itunesSearch', 'musicBrainz', 'youtubeMusic')),
    storefront TEXT NOT NULL DEFAULT '',
    external_id TEXT NOT NULL,
    release_id INTEGER NOT NULL REFERENCES releases (id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    date TEXT,
    kind TEXT,
    credit TEXT,
    copyright_holder TEXT,                            -- a confidence signal, never a reason on its own
    signals TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(signals)),
    first_seen_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (provider, storefront, external_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX release_sources_release ON release_sources (release_id);

-- Which store profile is an artist, with the evidence. Tied or unconfirmed links show nothing.
CREATE TABLE artist_links (
    artist_mbid TEXT NOT NULL CHECK (length(artist_mbid) = 36),
    provider TEXT NOT NULL,
    storefront TEXT NOT NULL DEFAULT '',
    external_id TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('confirmed', 'single', 'tied', 'unconfirmed')),
    shared_titles INTEGER NOT NULL,
    checked_at_ms INTEGER NOT NULL,
    PRIMARY KEY (artist_mbid, provider, storefront, external_id)
) STRICT, WITHOUT ROWID;

-- The daily refresh, per artist and not per person.
CREATE TABLE calendar_refresh (
    artist_mbid TEXT PRIMARY KEY CHECK (length(artist_mbid) = 36),
    next_at_ms INTEGER NOT NULL,
    last_ok_at_ms INTEGER,
    failures INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX calendar_refresh_due ON calendar_refresh (next_at_ms);

CREATE TABLE maintenance_runs (
    task TEXT PRIMARY KEY,
    last_run_at_ms INTEGER NOT NULL,
    rows_removed INTEGER NOT NULL
) STRICT;
