-- Playlists shared between people. `playlists.account_id` is one of them like any other: when that
-- person leaves, the playlist passes to whoever has been in it longest.
CREATE TABLE playlist_members (
    playlist_id INTEGER NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    joined_at_ms INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX playlist_members_account ON playlist_members (account_id);

-- Navidrome gives one song a different id in each library. An entry keeps the id of whoever added
-- it (`source_id`); this says which id each person has for it, as Navidrome confirmed. A row whose two
-- ids are equal is the person whose song it is. No row: the song is not known to be in that library.
CREATE TABLE shared_songs (
    source_id TEXT NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    own_id TEXT NOT NULL,
    PRIMARY KEY (source_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX shared_songs_account ON shared_songs (account_id, own_id);

-- Who added each library song of a shared playlist. It is only what they say: the song goes to the
-- others when that person has it, and never because somebody shared it in another playlist.
CREATE TABLE playlist_claims (
    playlist_id INTEGER NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    source_id TEXT NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, source_id, account_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX playlist_claims_account ON playlist_claims (account_id);
