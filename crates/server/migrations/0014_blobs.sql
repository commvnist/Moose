-- Attachments: sealed files uploaded for a channel or conversation and
-- attached to one message. The server never holds their keys.
CREATE TABLE blobs (
    id BYTEA PRIMARY KEY CHECK (length(id) = 16),
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    uploader BYTEA NOT NULL,
    size BIGINT NOT NULL CHECK (size > 0),
    token_hash BYTEA NOT NULL,
    token_expires BIGINT NOT NULL,
    read_hash BYTEA NOT NULL CHECK (length(read_hash) = 32),
    complete BOOLEAN NOT NULL DEFAULT false,
    removed BOOLEAN NOT NULL DEFAULT false,
    -- Marked by the sweep, which then deletes the file and the row.
    doomed BOOLEAN NOT NULL DEFAULT false,
    -- Set null when the message goes, which stops it being served at once.
    message BIGINT REFERENCES messages (id) ON DELETE SET NULL,
    -- Kept once set, so a blob whose message went is never attached again.
    attached_at BIGINT,
    created_at BIGINT NOT NULL
);
CREATE INDEX blobs_message ON blobs (message) WHERE message IS NOT NULL;
CREATE INDEX blobs_waiting ON blobs (uploader) WHERE attached_at IS NULL;
CREATE INDEX blobs_doomed ON blobs (id) WHERE doomed;

-- The bytes of every blob neither removed nor marked for deletion, changed
-- only in the transactions that change that, under this row's lock.
CREATE TABLE media_usage (
    only_row BOOLEAN PRIMARY KEY DEFAULT true CHECK (only_row),
    bytes BIGINT NOT NULL CHECK (bytes >= 0)
);
INSERT INTO media_usage (only_row, bytes) VALUES (true, 0);
