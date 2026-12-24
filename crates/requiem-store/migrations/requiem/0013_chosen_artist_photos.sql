-- The photo a person chose for an artist of their library (#95), before the library's own and the one Requiem finds.
CREATE TABLE chosen_artist_photos (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    artist TEXT NOT NULL,                            -- the name without case or extra spaces, as the artist index joins it
    token BLOB NOT NULL UNIQUE CHECK (length(token) = 16), -- names the image for the clients
    image BLOB NOT NULL CHECK (length(image) <= 1048576), -- JPEG of at most 500 pixels a side
    small BLOB NOT NULL CHECK (length(small) <= 1048576), -- the same for lists
    channel_id TEXT,                                 -- the YouTube Music page it comes from; NULL: an image of the person's own
    chosen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, artist)
) STRICT;
