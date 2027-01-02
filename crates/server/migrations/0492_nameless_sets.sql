-- A release set no longer says who opened it, only what shows that it is
-- theirs: a hash of its secret. Those open now name their opener, and go.
DELETE FROM file_sets;
DROP INDEX file_sets_opener;
ALTER TABLE file_sets DROP COLUMN opener;
ALTER TABLE file_sets ADD COLUMN opener_hash BYTEA NOT NULL CHECK (length(opener_hash) = 32);
-- Bytes that the set's tokens paid for and no file of it took yet.
ALTER TABLE file_sets ADD COLUMN credit BIGINT NOT NULL DEFAULT 0;
CREATE INDEX file_sets_channel ON file_sets (space, channel);

-- The places an open set holds, each known by the hash of its token, so
-- nobody has more sets open than places.
CREATE TABLE set_places (
    place BYTEA PRIMARY KEY CHECK (length(place) = 32),
    file_set BYTEA NOT NULL REFERENCES file_sets (id) ON DELETE CASCADE
);
CREATE INDEX set_places_set ON set_places (file_set);

-- What each member asked for as their places of a week, hashed: nothing else is
-- answered for that week. The member is a mark whose key isn't kept here.
CREATE TABLE places_given (
    member BYTEA NOT NULL,
    week BIGINT NOT NULL,
    asked BYTEA NOT NULL CHECK (length(asked) = 32),
    PRIMARY KEY (member, week)
);
