-- The release calendar as the server fills it (#89). No code wrote these tables before this step and the file is
-- rebuildable, so they are created again with what a release shows: the id clients keep, its songs and a cover.
DROP TABLE release_sources;
DROP TABLE release_artists;
DROP TABLE releases;

CREATE TABLE releases (
    id INTEGER PRIMARY KEY,
    public_id TEXT NOT NULL UNIQUE CHECK (length(public_id) = 36), -- derived from its first source: the same after a rebuild
    release_group_mbid TEXT UNIQUE CHECK (release_group_mbid IS NULL OR length(release_group_mbid) = 36),
    title TEXT NOT NULL,
    match_key TEXT NOT NULL,                         -- the title without credits or store marks, to join sources
    kind TEXT NOT NULL CHECK (kind IN ('album', 'ep', 'single', 'other')),
    credit TEXT NOT NULL,                            -- the artists as printed
    date TEXT,                                       -- YYYY, YYYY-MM or YYYY-MM-DD: the original date
    status TEXT NOT NULL CHECK (status IN ('confirmed', 'unconfirmed', 'reissue')),
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    corroborated INTEGER NOT NULL CHECK (corroborated IN (0, 1)), -- MusicBrainz dates it: never taken for a re-upload
    tracks TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(tracks)), -- [{title, artist, duration}]
    cover TEXT,                                      -- Cover Art Archive or YouTube Music; never a store's artwork
    first_seen_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX releases_date ON releases (date);
CREATE INDEX releases_key ON releases (match_key);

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
