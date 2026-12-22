-- The generated lists of Inicio (#88): what each list shows, in the shelf's order, and what one
-- account's last update found.
--
-- No code wrote generated lists before this step, so their tables are rebuilt with the states the
-- web distinguishes (a weekly list still to activate, a list without songs yet) and with what an
-- entry shows. The guard stops the migration if a row exists after all.
CREATE TEMP TABLE generated_rows_guard (n INTEGER NOT NULL CHECK (n = 0));
INSERT INTO generated_rows_guard
    SELECT (SELECT count(*) FROM generated_playlists) + (SELECT count(*) FROM generated_entries);
DROP TABLE generated_rows_guard;

DROP INDEX generated_track;
DROP TABLE generated_entries;
DROP TABLE generated_playlists;

CREATE TABLE generated_playlists (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    key TEXT NOT NULL,                                -- weekly, similar:<artist MBID>, repeat, rediscover
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('ready', 'error', 'empty', 'inactive')),
    error TEXT,
    shelf INTEGER NOT NULL,                           -- order on Inicio
    updated_at_ms INTEGER NOT NULL,                   -- when its songs last changed
    PRIMARY KEY (account_id, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE generated_entries (
    account_id INTEGER NOT NULL,
    key TEXT NOT NULL,
    position INTEGER NOT NULL,
    entry_id BLOB NOT NULL CHECK (length(entry_id) = 16),
    track_id INTEGER NOT NULL REFERENCES tracks (id),
    report_id INTEGER NOT NULL REFERENCES track_reports (id), -- shown as found, as a mixed playlist shows its own report
    cover TEXT,                                       -- an external song's thumbnail, as the provider gave it
    wanted TEXT,                                      -- the proposal it answers, so the next update reuses it
    PRIMARY KEY (account_id, key, position),
    FOREIGN KEY (account_id, key) REFERENCES generated_playlists (account_id, key) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX generated_track ON generated_entries (track_id);
CREATE INDEX generated_report ON generated_entries (report_id);

-- One account's last update: when it ran, its error, and what the web explains with (the profile's
-- state, the weekly list's counts, whether a listen existed, the similar artists' row).
CREATE TABLE home_state (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    checked_at_ms INTEGER NOT NULL,
    error TEXT,
    value TEXT NOT NULL CHECK (json_valid(value))
) STRICT;
