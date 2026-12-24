-- Import batches (#85): several playlists imported one after another, from Exportify's archive or
-- from what the owner's browser read from Spotify. A batch is a job of kind 'import_batch' whose
-- state is the queue's: queued while it is a proposal never started, then running, paused or
-- done. Each playlist becomes an ordinary import, started when the previous one stops.

CREATE TABLE import_batches (
    job_id INTEGER PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('zip', 'spotify')),
    -- Why a batch stopped starting playlists: the person, the session, another import running.
    reason TEXT CHECK (reason IS NULL OR reason IN ('user', 'session', 'busy'))
) STRICT;

CREATE TABLE import_batch_playlists (
    job_id INTEGER NOT NULL REFERENCES import_batches (job_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,                       -- order of the archive or of the request
    name TEXT NOT NULL,
    total INTEGER NOT NULL,                          -- positions read
    note TEXT,                                       -- too_large, unreadable, empty, resource_limit…
    existing INTEGER NOT NULL CHECK (existing IN (0, 1)),  -- an import of this person had the name
    state TEXT NOT NULL CHECK (state IN ('idle', 'waiting', 'running', 'started', 'skipped', 'failed')),
    error TEXT,
    -- The import it became, by public id: the history of that import may be deleted on its own.
    import_public BLOB CHECK (import_public IS NULL OR length(import_public) = 16),
    -- The playlist as read, kept only until it starts or is left out.
    playlist TEXT CHECK (playlist IS NULL OR json_valid(playlist)),
    PRIMARY KEY (job_id, position)
) STRICT, WITHOUT ROWID;
CREATE INDEX import_batch_playlists_import ON import_batch_playlists (import_public)
    WHERE import_public IS NOT NULL;
