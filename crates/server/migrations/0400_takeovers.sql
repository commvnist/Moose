-- Each failover of a conversation this server knows of: its own, and those
-- the hub it copied from passed on (Takeover in gateway.proto).
CREATE TABLE takeovers (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    entry BIGINT NOT NULL,
    copied BIGINT NOT NULL,
    first BIGINT NOT NULL,
    -- Whether what this server's copy held of the ids between was compared
    -- with what that failover's hub has.
    compared BOOLEAN NOT NULL DEFAULT false,
    -- What stands behind the numbers: 0 another server's word, 1 what this
    -- server's own copy showed as it followed, 2 that it took over itself.
    trust SMALLINT NOT NULL DEFAULT 0,
    PRIMARY KEY (space, entry),
    CHECK (copied >= 0 AND copied < first)
);
-- The highest message id a replica's hub named when it last answered, noted
-- once it is out of reach.
ALTER TABLE spaces ADD COLUMN hub_through BIGINT;
-- No message id up to this is given there again, whatever the rows say: a
-- restore sets it, which can't know what was given since the backup.
ALTER TABLE spaces ADD COLUMN given_through BIGINT;
