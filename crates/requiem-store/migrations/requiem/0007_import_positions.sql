-- Playlist imports (#85) keep what the people reviewing them see in 0.X: every position state the
-- web shows, the destination Navidrome playlist and the per-position details of a choice.
--
-- No code wrote import positions, candidates or decisions before this step, so their tables are
-- rebuilt with the wider state list instead of copied. The guard below stops the migration if a
-- row exists after all: a CHECK failure aborts the step's transaction.
CREATE TEMP TABLE import_rows_guard (n INTEGER NOT NULL CHECK (n = 0));
INSERT INTO import_rows_guard
    SELECT (SELECT count(*) FROM import_positions) + (SELECT count(*) FROM import_candidates)
         + (SELECT count(*) FROM import_decisions) + (SELECT count(*) FROM imports);
DROP TABLE import_rows_guard;

DROP TRIGGER import_positions_insert;
DROP TRIGGER import_positions_state;
DROP TRIGGER import_positions_delete;
DROP TABLE import_progress;
DROP TABLE import_decisions;
DROP TABLE import_candidates;
DROP TABLE import_positions;

-- The destination is a Navidrome playlist, as in 0.X, not a mixed playlist.
ALTER TABLE imports ADD COLUMN playlist_ref TEXT;
-- The playlist's songs as the import last wrote or verified them: a different list means someone
-- else changed it, and the import stops instead of overwriting.
ALTER TABLE imports ADD COLUMN playlist_base TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(playlist_base));
-- Set before asking Navidrome to create the playlist; an unanswered request is not repeated.
ALTER TABLE imports ADD COLUMN create_intent INTEGER NOT NULL DEFAULT 0 CHECK (create_intent IN (0, 1));
ALTER TABLE imports ADD COLUMN phase TEXT NOT NULL DEFAULT 'playlist';
-- What the source said about itself: totals, completeness, warnings, snapshot.
ALTER TABLE imports ADD COLUMN source_info TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(source_info));
-- Seconds spent per stage, summed over runs.
ALTER TABLE imports ADD COLUMN timings TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(timings));

CREATE TABLE import_positions (
    job_id INTEGER NOT NULL REFERENCES imports (job_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,                       -- order of the source; repeats keep their own position
    report_id INTEGER NOT NULL REFERENCES track_reports (id),  -- the item as the source gave it
    source_item_id TEXT,                             -- stable id at the origin (Spotify track URI…)
    -- The item exactly as the source gave it, with 0.X's keys: the report keeps a normalised
    -- copy, this one keeps performers, album artist, track details and exact durations.
    source_track TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(source_track)),
    state TEXT NOT NULL CHECK (state IN ('pending', 'searching', 'downloading', 'indexing', 'ready',
                                         'review', 'not_found', 'search_failed', 'download_failed',
                                         'skipped', 'source_unavailable')),
    track_id INTEGER REFERENCES tracks (id),         -- the library song the playlist holds
    selected_track_id INTEGER REFERENCES tracks (id),  -- the provider recording chosen for it
    match_id INTEGER REFERENCES matches (id) ON DELETE SET NULL,
    decision TEXT CHECK (decision IS NULL OR decision IN ('confirmed', 'skipped')),
    outcome TEXT CHECK (outcome IS NULL OR outcome IN ('downloaded', 'existing')),
    reason TEXT,
    review_order INTEGER NOT NULL DEFAULT 0,
    -- Stage, timings, search attempts and the acoustic check: what the review screen explains.
    detail TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail)),
    revision INTEGER NOT NULL DEFAULT 0,             -- a choice compares this, not the job's revision
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (job_id, position)
) STRICT, WITHOUT ROWID;
CREATE INDEX import_positions_state ON import_positions (job_id, state);
-- An earlier choice for the same source item is reused (#85): looked up by report.
CREATE INDEX import_positions_report ON import_positions (report_id) WHERE decision = 'confirmed';
-- Retention looks rows up by what they point to (as 0002 did for the previous tables).
CREATE INDEX positions_report ON import_positions (report_id);
CREATE INDEX positions_track ON import_positions (track_id) WHERE track_id IS NOT NULL;
CREATE INDEX positions_selected ON import_positions (selected_track_id) WHERE selected_track_id IS NOT NULL;
CREATE INDEX positions_match ON import_positions (match_id) WHERE match_id IS NOT NULL;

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
CREATE INDEX candidates_track ON import_candidates (track_id);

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

-- The manual inbox outlives the import it came from (0.X keeps the origin's name and id after the
-- import's history is deleted), and records the library song once the person supplies it.
ALTER TABLE inbox_items ADD COLUMN origin_name TEXT NOT NULL DEFAULT '';
ALTER TABLE inbox_items ADD COLUMN origin_public BLOB CHECK (origin_public IS NULL OR length(origin_public) = 16);
ALTER TABLE inbox_items ADD COLUMN track_id INTEGER REFERENCES tracks (id);
ALTER TABLE inbox_items ADD COLUMN error TEXT;
-- The song as the import's source gave it: title, artist, album and duration.
ALTER TABLE inbox_items ADD COLUMN source_track TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(source_track));
CREATE INDEX inbox_track ON inbox_items (track_id) WHERE track_id IS NOT NULL;
