-- An import and an independent tag can both attest the same identifier.
ALTER TABLE recording_isrcs RENAME TO old_recording_isrcs;
CREATE TABLE recording_isrcs (
    isrc TEXT NOT NULL CHECK (isrc GLOB '[A-Z][A-Z][A-Z0-9][A-Z0-9][A-Z0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    recording_id INTEGER NOT NULL REFERENCES recordings (id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('musicbrainz', 'tag', 'import', 'store')),
    PRIMARY KEY (isrc, recording_id, source)
) STRICT, WITHOUT ROWID;
INSERT INTO recording_isrcs SELECT * FROM old_recording_isrcs;
DROP TABLE old_recording_isrcs;
CREATE INDEX recording_isrcs_recording ON recording_isrcs (recording_id);

-- Index reverse references so removing a batch of expired rows doesn't scan the entire library per row.
CREATE INDEX reports_recording_mbid ON track_reports (recording_mbid) WHERE recording_mbid IS NOT NULL;
CREATE INDEX calendar_artist_mbid ON calendar_artists (artist_mbid);
CREATE INDEX listens_report ON listens (report_id);
CREATE INDEX listens_track ON listens (track_id);
CREATE INDEX positions_report ON import_positions (report_id);
CREATE INDEX positions_track ON import_positions (track_id) WHERE track_id IS NOT NULL;
CREATE INDEX positions_match ON import_positions (match_id) WHERE match_id IS NOT NULL;
CREATE INDEX candidates_track ON import_candidates (track_id);
CREATE INDEX preferences_track ON track_preferences (track_id);
CREATE INDEX downloads_track ON downloads (track_id) WHERE track_id IS NOT NULL;
CREATE INDEX downloads_job ON downloads (job_id) WHERE job_id IS NOT NULL;
CREATE INDEX inbox_report ON inbox_items (report_id);
CREATE INDEX matches_superseded ON matches (superseded_by) WHERE superseded_by IS NOT NULL;
CREATE INDEX generated_track ON generated_entries (track_id);

-- Recents and suggestions roll over. Explicit user preferences must never be evicted.
CREATE TRIGGER trim_recents AFTER INSERT ON recent_playlists BEGIN
    DELETE FROM recent_playlists WHERE account_id = new.account_id AND (kind,ref) IN (
        SELECT kind,ref FROM recent_playlists WHERE account_id = new.account_id
        ORDER BY played_at_ms DESC, kind, ref LIMIT -1 OFFSET 20);
END;
CREATE TRIGGER trim_recommendations AFTER INSERT ON recommendations BEGIN
    DELETE FROM recommendations WHERE id IN (
        SELECT id FROM recommendations WHERE account_id = new.account_id
        ORDER BY created_at_ms DESC, id DESC LIMIT -1 OFFSET 30);
END;
CREATE TRIGGER limit_preferences AFTER INSERT ON track_preferences
    WHEN (SELECT count(*) FROM track_preferences WHERE account_id = new.account_id) > 5000
    BEGIN SELECT RAISE(ABORT, 'track preference limit'); END;

DELETE FROM recent_playlists WHERE (account_id,kind,ref) IN (
    SELECT account_id,kind,ref FROM (
        SELECT account_id,kind,ref,row_number() OVER (
            PARTITION BY account_id ORDER BY played_at_ms DESC,kind,ref) AS n FROM recent_playlists
    ) WHERE n > 20);
DELETE FROM recommendations WHERE id IN (
    SELECT id FROM (
        SELECT id,row_number() OVER (PARTITION BY account_id ORDER BY created_at_ms DESC,id DESC) AS n
        FROM recommendations
    ) WHERE n > 30);
