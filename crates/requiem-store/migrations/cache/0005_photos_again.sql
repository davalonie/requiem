-- «No photo» was also kept for artists whose page has another name (#95): they are looked for again.
DELETE FROM artist_portraits WHERE subject IS NULL;

-- When each answer came: a list that is open asks for what is new.
ALTER TABLE artist_portraits ADD COLUMN found_at_ms INTEGER NOT NULL DEFAULT 0;
-- 1: YouTube Music has no photo of this artist, and Wikimedia Commons is still to be asked.
ALTER TABLE artist_portraits ADD COLUMN commons_left INTEGER NOT NULL DEFAULT 0 CHECK (commons_left IN (0, 1));
