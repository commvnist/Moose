-- Groups of text channels shared by readers. `groups.channel` and
-- `group_commits.channel` now hold a group's name, which in per-channel
-- mode is its channel's id, as before.

-- Each text channel's run through groups: its epoch at group epoch g of a
-- segment is channel_start + (g - group_start). A segment starts when a
-- group's commit first carries the channel; the one before it ends at the
-- entry that moved the channel.
CREATE TABLE group_segments (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    channel_start BIGINT NOT NULL CHECK (channel_start >= 0),
    group_name BIGINT NOT NULL,
    group_start BIGINT NOT NULL CHECK (group_start >= 0),
    ended_at_head BIGINT,
    PRIMARY KEY (space, channel, channel_start)
);
-- Every group so far is its channel's own: one segment, epochs as they are.
INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
SELECT space, channel, start_epoch, channel, start_epoch FROM groups;

-- Who is computing the change a group needs, so no other device does at
-- the same time; a lease lapses at expires_at (unix seconds).
CREATE TABLE commit_leases (
    space BIGINT NOT NULL,
    group_name BIGINT NOT NULL,
    head_sequence BIGINT NOT NULL,
    device_key BYTEA NOT NULL,
    expires_at BIGINT NOT NULL,
    PRIMARY KEY (space, group_name)
);
