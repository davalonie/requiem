-- Personal lists keep the track as their owner reported it (#78, #79).
--
-- `tracks` is shared: its title, credit and album come from the first report and are only
-- corrected from an authoritative source. A favourite or a playlist entry shows what its own
-- account saved, never what another account reported for the same video or URL, exactly as
-- `listens` already does with `report_id`.

-- Rows written before this step get one report per track, copied from the shared row. Its digest
-- is random because SQLite has no SHA-256; a later identical report simply adds a second row.
CREATE TEMP TABLE carried_reports (track_id INTEGER PRIMARY KEY, report_id INTEGER NOT NULL);
INSERT INTO track_reports (digest, source, source_id, title, artist_credit, album, duration_ms, isrc)
    SELECT randomblob(16), t.source, t.source_id, t.title, t.artist_credit, t.album, t.duration_ms, t.isrc
    FROM tracks t
    WHERE t.id IN (SELECT track_id FROM track_preferences UNION SELECT track_id FROM playlist_entries)
    ORDER BY t.id;
INSERT INTO carried_reports
    SELECT t.id, r.id FROM tracks t JOIN track_reports r
        ON r.source = t.source AND r.source_id = t.source_id
    WHERE t.id IN (SELECT track_id FROM track_preferences UNION SELECT track_id FROM playlist_entries)
    AND r.id = (SELECT max(id) FROM track_reports WHERE source = t.source AND source_id = t.source_id);

DROP TRIGGER limit_preferences;
ALTER TABLE track_preferences RENAME TO old_track_preferences;
CREATE TABLE track_preferences (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    report_id INTEGER NOT NULL REFERENCES track_reports (id),
    favorite INTEGER NOT NULL CHECK (favorite IN (0, 1)),
    rating INTEGER NOT NULL CHECK (rating BETWEEN 0 AND 5),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (account_id, track_id)
) STRICT, WITHOUT ROWID;
INSERT INTO track_preferences
    SELECT p.account_id, p.track_id, c.report_id, p.favorite, p.rating, p.updated_at_ms
    FROM old_track_preferences p JOIN carried_reports c ON c.track_id = p.track_id;
DROP TABLE old_track_preferences;
CREATE INDEX track_preferences_updated ON track_preferences (account_id, updated_at_ms);
CREATE INDEX preferences_track ON track_preferences (track_id);
CREATE INDEX preferences_report ON track_preferences (report_id);
CREATE TRIGGER limit_preferences AFTER INSERT ON track_preferences
    WHEN (SELECT count(*) FROM track_preferences WHERE account_id = new.account_id) > 5000
    BEGIN SELECT RAISE(ABORT, 'track preference limit'); END;

ALTER TABLE playlist_entries RENAME TO old_playlist_entries;
CREATE TABLE playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES playlists (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    entry_id BLOB NOT NULL CHECK (length(entry_id) = 16),
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    report_id INTEGER NOT NULL REFERENCES track_reports (id),
    PRIMARY KEY (playlist_id, position),
    UNIQUE (playlist_id, entry_id)
) STRICT, WITHOUT ROWID;
INSERT INTO playlist_entries
    SELECT e.playlist_id, e.position, e.entry_id, e.track_id, c.report_id
    FROM old_playlist_entries e JOIN carried_reports c ON c.track_id = e.track_id;
DROP TABLE old_playlist_entries;
CREATE INDEX playlist_entries_track ON playlist_entries (track_id);
CREATE INDEX playlist_entries_report ON playlist_entries (report_id);

DROP TABLE carried_reports;
