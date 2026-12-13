-- A conversation moved back to a server it left is stored there twice:
-- the copy that moved away, kept for its log, and the one it moved back
-- to, whose entries have the same hashes. An entry's hash is unique only
-- within its space, as its key (space, sequence) and each entry's link to
-- the one before already make it; nothing finds an entry by hash alone.
ALTER TABLE governance_log DROP CONSTRAINT IF EXISTS governance_log_hash_key;
