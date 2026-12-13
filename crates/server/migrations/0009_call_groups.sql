-- Each call's MLS group, as `groups` keeps a channel's: one row per
-- channel with a call, kept after the call so the next call's group
-- starts at a later call epoch and never reuses a group id. When a call
-- ends, its commits go and `start_epoch` moves to `epoch`, so only a new
-- group can carry on from there.
CREATE TABLE call_groups (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    epoch BIGINT NOT NULL CHECK (epoch >= 0),
    head_sequence BIGINT NOT NULL,
    start_epoch BIGINT NOT NULL CHECK (start_epoch >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (space, channel)
);

-- A call group's commits, by the call epoch they start.
CREATE TABLE call_commits (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    epoch BIGINT NOT NULL,
    commit BYTEA NOT NULL,
    welcome BYTEA,
    head_sequence BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, channel, epoch),
    FOREIGN KEY (space, channel) REFERENCES call_groups (space, channel) ON DELETE CASCADE
);

-- Key packages for call groups, apart from those for channel groups: a
-- device keeps their secrets only while its app runs, and each publish
-- replaces its earlier call packages.
ALTER TABLE key_packages ADD COLUMN call BOOLEAN NOT NULL DEFAULT false;
DROP INDEX key_packages_device;
DROP INDEX key_packages_one_last_resort;
CREATE INDEX key_packages_device ON key_packages (space, device_key, call, last_resort, id);
CREATE UNIQUE INDEX key_packages_one_last_resort ON key_packages (space, device_key, call) WHERE last_resort;
