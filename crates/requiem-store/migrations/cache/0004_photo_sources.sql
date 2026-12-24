-- Artist photos from more than one source (#51): YouTube Music first, then Wikimedia Commons. A subject names whose
-- photo it is where it was found: `youtube:<channel>` or `musicbrainz:<MBID>`.
DROP TABLE artist_portraits;
DROP TABLE artist_photos;

-- Who the artist of some songs is. The key is a digest of the name and some titles, so nothing here names a library
-- or an account.
CREATE TABLE artist_portraits (
    evidence BLOB PRIMARY KEY CHECK (length(evidence) = 16),
    subject TEXT,                                    -- NULL: no source has a photo of this artist, or it is not clear who it is
    expires_at_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE artist_photos (
    subject TEXT PRIMARY KEY,
    name TEXT,                                       -- of the channel, as its page says it
    token BLOB UNIQUE CHECK (token IS NULL OR length(token) = 16), -- names the image for the clients; NULL: there is none
    image BLOB,                                      -- JPEG of at most 500 pixels a side
    small BLOB,                                      -- the same for lists
    author TEXT,                                     -- with a free licence: whose it is
    license TEXT,
    license_url TEXT,
    page TEXT,                                       -- where the photo comes from, shown with it
    expires_at_ms INTEGER NOT NULL,
    used_at_ms INTEGER NOT NULL,
    CHECK ((token IS NULL) = (image IS NULL) AND (token IS NULL) = (small IS NULL))
) STRICT;
CREATE INDEX artist_photos_used ON artist_photos (used_at_ms);
