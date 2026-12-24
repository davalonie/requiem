-- requiem.db, version 4: a listen of a Navidrome song also keeps the song as Navidrome described it when the
-- listen arrived (#80). report_id stays the evidence as the client sent it; summaries read the resolved report
-- when there is one, like 0.X's canonical payload. Null for other sources and for songs Navidrome no longer has.
ALTER TABLE listens ADD COLUMN resolved_report_id INTEGER REFERENCES track_reports (id);
CREATE INDEX listens_resolved ON listens (resolved_report_id) WHERE resolved_report_id IS NOT NULL;
