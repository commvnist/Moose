-- Messages deleted lately, so a try of one that comes again (its app closed
-- before it heard that the message was stored) is answered, not stored.
-- `mark` is the SHA-256 of the channel, the send id, which only the
-- message's readers know, and the deletion tag, which only its sender can
-- make (none: empty); nothing here says who sent it.
CREATE TABLE deleted_sends (
    space       BIGINT NOT NULL,
    mark        BYTEA  NOT NULL CHECK (length(mark) = 32),
    message     BIGINT NOT NULL,
    server_time BIGINT NOT NULL,
    deleted_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, mark)
);
CREATE INDEX deleted_sends_age ON deleted_sends (deleted_at);
