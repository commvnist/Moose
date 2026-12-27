-- When each member's allowances of changes to a group's encryption are full
-- again (delivery.rs): one row while they aren't. Swept hourly.
CREATE TABLE commit_pace (
    space BIGINT NOT NULL,
    group_name BIGINT NOT NULL,
    identity BYTEA NOT NULL CHECK (length(identity) = 32),
    full_at TIMESTAMPTZ NOT NULL,
    -- The same for changes that follow an entry of somebody else's.
    following_full_at TIMESTAMPTZ NOT NULL,
    -- When it was last counted: later than now once the clock was set back.
    counted_at TIMESTAMPTZ NOT NULL,
    -- The last group they started, by its first epoch, and when.
    started BIGINT,
    started_at TIMESTAMPTZ,
    PRIMARY KEY (space, group_name, identity)
);

-- Whose device sent each change to a group's encryption, for those who may
-- remove members, should nobody be able to read it. Kept for a week.
CREATE TABLE commit_senders (
    space BIGINT NOT NULL,
    group_name BIGINT NOT NULL,
    epoch BIGINT NOT NULL,
    identity BYTEA NOT NULL CHECK (length(identity) = 32),
    sent_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, group_name, epoch)
);
