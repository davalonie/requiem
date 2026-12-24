-- «Novedades para ti» (#89): one account's side of the shared calendar in cache.db.

-- The followed artist's name, as the account's listens or the provider spell it. No code wrote this table before.
ALTER TABLE calendar_artists ADD COLUMN name TEXT NOT NULL DEFAULT '';

-- When this account's calendar was last prepared. `seeded`: it had listens or similar artists by then; an empty
-- one is prepared again after the first listen instead of the next day. `owned`: releases already in the
-- person's library, which are not news.
CREATE TABLE calendar_state (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    checked_at_ms INTEGER NOT NULL,
    seeded INTEGER NOT NULL CHECK (seeded IN (0, 1)),
    owned TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(owned))
) STRICT;
