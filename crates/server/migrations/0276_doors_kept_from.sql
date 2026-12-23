-- Servers dealt with only for people banned from this server's community:
-- they aren't told its door. `asked_at`: the last hello, Unix seconds.
ALTER TABLE doors ADD COLUMN kept_from BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE doors ADD COLUMN asked_at BIGINT NOT NULL DEFAULT 0;
