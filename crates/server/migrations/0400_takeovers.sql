-- Each failover of a conversation this server knows of: its own, and those
-- the hub it copied from passed on (Takeover in gateway.proto).
CREATE TABLE takeovers (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    entry BIGINT NOT NULL,
    copied BIGINT NOT NULL,
    first BIGINT NOT NULL,
    PRIMARY KEY (space, entry),
    CHECK (copied >= 0 AND copied < first)
);
-- The highest message id a replica's hub named when it last answered, noted
-- once it is out of reach.
ALTER TABLE spaces ADD COLUMN hub_through BIGINT;
