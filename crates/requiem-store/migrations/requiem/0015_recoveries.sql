-- requiem.db, version 15: songs of YouTube whose file is gone, downloaded again into the same place (#101).
CREATE TABLE recoveries (
    library_id INTEGER NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    video_id TEXT NOT NULL,
    lost_video TEXT NOT NULL,        -- the one it came from, when the person chose another
    path TEXT NOT NULL,              -- where the file was: the same path is the same song for Navidrome
    state TEXT NOT NULL CHECK (state IN ('waiting', 'done', 'failed', 'gone', 'left')),
    reason TEXT,
    song TEXT NOT NULL CHECK (json_valid(song)),     -- the tags it had
    position INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (library_id, video_id)
) STRICT, WITHOUT ROWID;
