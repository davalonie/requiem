-- requiem.db, version 12: which video each saved song came from, and who YouTube Music credits on it (#51).
-- The channel says who an artist is better than a name does, and a video may be gone later.

-- The song as its file was tagged: what the library lists it by.
CREATE TABLE song_videos (
    library_id INTEGER NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    video_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    PRIMARY KEY (library_id, video_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX song_videos_video ON song_videos (video_id);

-- Public: each performer with their own channel, in the order of the credit. No library here.
CREATE TABLE video_artists (
    video_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    channel_id TEXT,                                 -- NULL: YouTube Music has no page for this name
    PRIMARY KEY (video_id, position)
) STRICT, WITHOUT ROWID;
