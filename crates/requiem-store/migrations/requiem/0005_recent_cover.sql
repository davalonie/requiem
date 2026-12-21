-- requiem.db, version 5: a recent playlist keeps the cover id it had when it was played (#79), as 0.X kept
-- it in the recent entry. For a Navidrome playlist that is Navidrome's own cover id; a custom cover uploaded
-- later still wins when the list is read.
ALTER TABLE recent_playlists ADD COLUMN cover_art TEXT;
