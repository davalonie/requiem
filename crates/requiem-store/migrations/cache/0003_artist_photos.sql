-- Photos for the artists a library has none of (#51): public images with a free licence.

-- Who the artist of some songs is. The key is a digest of the name and some titles, so nothing here names a library
-- or an account.
CREATE TABLE artist_portraits (
    evidence BLOB PRIMARY KEY CHECK (length(evidence) = 16),
    artist_mbid TEXT CHECK (artist_mbid IS NULL OR length(artist_mbid) = 36), -- NULL: unknown, or one of several homonyms
    expires_at_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE artist_photos (
    artist_mbid TEXT PRIMARY KEY CHECK (length(artist_mbid) = 36),
    token BLOB UNIQUE CHECK (token IS NULL OR length(token) = 16), -- names the image for the clients; NULL: no free photo
    image BLOB,                                      -- JPEG of at most 500 pixels a side
    small BLOB,                                      -- the same for lists
    author TEXT,
    license TEXT,
    license_url TEXT,
    page TEXT,                                       -- where the photo comes from, shown with its author
    expires_at_ms INTEGER NOT NULL,
    used_at_ms INTEGER NOT NULL,
    CHECK ((token IS NULL) = (image IS NULL) AND (token IS NULL) = (small IS NULL))
) STRICT;
CREATE INDEX artist_photos_used ON artist_photos (used_at_ms);
