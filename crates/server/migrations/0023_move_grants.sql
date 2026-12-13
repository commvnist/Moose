-- The member's signed grant to copy a conversation here, for a server
-- that is no member's home: its old hub serves the copy, and takes the
-- move, only with it. Null for a copy made for a home account.
ALTER TABLE spaces ADD COLUMN moved_grant BYTEA;
