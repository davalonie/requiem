-- requiem.db, version 6: what a single download needs to answer as 0.X did (#85). The job keeps the
-- state (queued, running, done, error, cancelled); the download keeps the song as the person asked for
-- it, the domain it came from, the step it is on while running, and the file it published, relative
-- to the library root.
ALTER TABLE downloads ADD COLUMN report_id INTEGER REFERENCES track_reports (id);
ALTER TABLE downloads ADD COLUMN origin TEXT NOT NULL DEFAULT 'youtube_music'
    CHECK (origin IN ('youtube', 'youtube_music'));
ALTER TABLE downloads ADD COLUMN stage TEXT
    CHECK (stage IS NULL OR stage IN ('downloading', 'tagging', 'scanning'));
ALTER TABLE downloads ADD COLUMN file_path TEXT;
-- A job has one download: the index of version 2 becomes unique.
DROP INDEX downloads_job;
CREATE UNIQUE INDEX downloads_job ON downloads (job_id) WHERE job_id IS NOT NULL;
