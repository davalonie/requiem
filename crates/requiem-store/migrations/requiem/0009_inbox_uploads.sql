-- The owner's own MP3 for a song of the manual inbox (#85). The marker is written in the file's
-- comment before it is published, so the song Navidrome indexes is found again after a restart;
-- the library is the one it went to, so a changed assignment is never mistaken for it.
ALTER TABLE inbox_items ADD COLUMN upload_marker TEXT;
ALTER TABLE inbox_items ADD COLUMN library_id INTEGER REFERENCES libraries (id) ON DELETE SET NULL;
