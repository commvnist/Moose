-- When each member's allowance of changes to a group's encryption is full
-- again (delivery.rs): one row while it isn't. Swept hourly.
CREATE TABLE commit_pace (
    space BIGINT NOT NULL,
    group_name BIGINT NOT NULL,
    identity BYTEA NOT NULL CHECK (length(identity) = 32),
    full_at TIMESTAMPTZ NOT NULL,
    -- The last group they started, by its first epoch, and when.
    started BIGINT,
    started_at TIMESTAMPTZ,
    PRIMARY KEY (space, group_name, identity)
);
