-- A release set is the files of one publication, held together until its
-- message takes them all. The server knows who opened it and where it is to be
-- published, never what the files are.
CREATE TABLE file_sets (
    id BYTEA PRIMARY KEY CHECK (length(id) = 16),
    space BIGINT NOT NULL, channel BIGINT NOT NULL, thread BIGINT NOT NULL,
    release BYTEA NOT NULL,            -- its own id, or that of the version it adds to
    adds_to BIGINT NOT NULL DEFAULT 0,
    opener BYTEA NOT NULL,
    opened_at BIGINT NOT NULL, touched_at BIGINT NOT NULL
);
CREATE INDEX file_sets_opener ON file_sets (space, opener);
ALTER TABLE blobs ADD COLUMN file_set BYTEA, ADD COLUMN release BYTEA, ADD COLUMN is_list BOOLEAN NOT NULL DEFAULT false;
CREATE INDEX blobs_release ON blobs (space, release) WHERE release IS NOT NULL;
CREATE INDEX blobs_file_set ON blobs (file_set) WHERE file_set IS NOT NULL;
ALTER TABLE messages ADD COLUMN release BYTEA;
CREATE INDEX messages_release ON messages (space, release) WHERE release IS NOT NULL;
-- In a copy kept of another server: how many files that server said a
-- release's message has, until that many are noted here.
ALTER TABLE messages ADD COLUMN unlisted INTEGER;
CREATE INDEX messages_unlisted ON messages (space) WHERE unlisted IS NOT NULL;

-- Whether the message adds files to its release's version. Stored, since a
-- failover may number an addition below its version.
ALTER TABLE messages ADD COLUMN adds_files BOOLEAN NOT NULL DEFAULT false;
