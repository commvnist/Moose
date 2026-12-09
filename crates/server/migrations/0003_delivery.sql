-- One MLS group per channel. The server cannot read the group; it orders
-- the group's commits, one per epoch.
CREATE TABLE groups (
    channel BIGINT PRIMARY KEY,
    epoch BIGINT NOT NULL CHECK (epoch >= 0),         -- +1 per accepted commit
    head_sequence BIGINT NOT NULL CHECK (head_sequence >= 0) -- log head of the last commit
);

-- Each group's commits, by the epoch they start.
CREATE TABLE group_commits (
    channel BIGINT NOT NULL REFERENCES groups ON DELETE CASCADE,
    epoch BIGINT NOT NULL,
    commit BYTEA NOT NULL,
    welcome BYTEA,
    head_sequence BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (channel, epoch)
);

-- Sealed messages. The server sees only who sent what size when.
CREATE TABLE messages (
    id BIGSERIAL PRIMARY KEY,
    channel BIGINT NOT NULL,
    sender_device BYTEA NOT NULL,
    epoch BIGINT NOT NULL,
    envelope BYTEA NOT NULL,
    server_time BIGINT NOT NULL
);
CREATE INDEX messages_channel ON messages (channel, id);
CREATE INDEX messages_time ON messages (server_time);

-- Key packages devices publish so others can add them to groups.
-- A claim takes the oldest and removes it; a device's one last-resort
-- package is returned once the others are gone, and kept.
CREATE TABLE key_packages (
    id BIGSERIAL PRIMARY KEY,
    device_key BYTEA NOT NULL,
    package BYTEA NOT NULL,
    last_resort BOOLEAN NOT NULL DEFAULT false
);
CREATE INDEX key_packages_device ON key_packages (device_key, last_resort, id);
CREATE UNIQUE INDEX key_packages_one_last_resort ON key_packages (device_key) WHERE last_resort;

-- Which device answers each keyring request, so only one does; a claim
-- older than 5 minutes may be taken over.
CREATE TABLE keyring_answers (
    message_id BIGINT PRIMARY KEY REFERENCES messages ON DELETE CASCADE,
    device_key BYTEA NOT NULL,
    claimed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
