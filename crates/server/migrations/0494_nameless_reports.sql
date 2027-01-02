-- A report comes with a token that names nobody. Its body is stored once, and
-- each moderator's device gets the key to it alone. Reports of before have no
-- such body.
DELETE FROM reports;
ALTER TABLE reports ADD COLUMN body BYTEA NOT NULL;
