-- The songs saved before version 12, from what is known of their downloads and imports. The conversion of a 0.X
-- installation runs this too, once its rows are in.
INSERT OR IGNORE INTO song_videos (library_id, video_id, title, artist)
    SELECT d.library_id, d.video_id, r.title, r.artist_credit
    FROM downloads d JOIN track_reports r ON r.id = d.report_id
    WHERE d.library_id IS NOT NULL AND d.file_path IS NOT NULL;
INSERT OR IGNORE INTO song_videos (library_id, video_id, title, artist)
    SELECT l.library_id, v.source_id, r.title, r.artist_credit
    FROM import_positions p
    JOIN jobs j ON j.id = p.job_id
    JOIN account_libraries l ON l.account_id = j.account_id AND l.access = 'owner'
    JOIN tracks v ON v.id = p.selected_track_id AND v.source = 'youtube'
    JOIN track_reports r ON r.id = p.report_id
    WHERE p.outcome = 'downloaded';
