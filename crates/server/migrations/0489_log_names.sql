-- The names, topics and reasons whose hashes alone the log holds, sealed as the
-- apps seal them. `place` is the channel or category, by the sequence of the
-- entry that made it, or the entry that gives the reason. Only those that
-- stand are here: what replaces or deletes one deletes its row.
CREATE TABLE log_names (
    space BIGINT NOT NULL,
    hash BYTEA NOT NULL CHECK (length(hash) = 32),
    place BIGINT NOT NULL,
    sealed BYTEA NOT NULL,
    PRIMARY KEY (space, hash, place)
);

-- Those that changes which the log lost hold the hashes of.
ALTER TABLE lost_entries ADD COLUMN names BYTEA[] NOT NULL DEFAULT '{}';
