-- Spaces: the server hosts several signed logs. Space 0 is its community;
-- each other space is a direct or group conversation founded by one of
-- its home accounts. Every table a log or its groups own gains the space
-- in its key. An image from before this migration can't run on it.

CREATE TABLE spaces (
    id BIGINT PRIMARY KEY CHECK (id > 0),
    creator BYTEA NOT NULL CHECK (length(creator) = 32), -- a home account's identity key
    kind SMALLINT NOT NULL CHECK (kind IN (1, 2)),         -- SpaceKind: direct, group
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX spaces_creator ON spaces (creator);

ALTER TABLE ban_prefixes DROP CONSTRAINT ban_prefixes_ban_sequence_fkey;
ALTER TABLE ban_prefixes ADD COLUMN space BIGINT NOT NULL DEFAULT 0;

ALTER TABLE governance_log ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
ALTER TABLE governance_log DROP CONSTRAINT governance_log_pkey;
ALTER TABLE governance_log ADD PRIMARY KEY (space, sequence);
ALTER TABLE ban_prefixes ADD FOREIGN KEY (space, ban_sequence)
    REFERENCES governance_log (space, sequence) ON DELETE CASCADE;
DROP INDEX ban_prefixes_prefix;
CREATE INDEX ban_prefixes_prefix ON ban_prefixes (space, prefix);

ALTER TABLE attestations ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
ALTER TABLE attestations DROP CONSTRAINT attestations_pkey;
ALTER TABLE attestations ADD PRIMARY KEY (space, signer);

ALTER TABLE member_presence ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
ALTER TABLE member_presence DROP CONSTRAINT member_presence_pkey;
ALTER TABLE member_presence ADD PRIMARY KEY (space, identity_key);

ALTER TABLE group_commits DROP CONSTRAINT group_commits_channel_fkey;
ALTER TABLE groups ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
ALTER TABLE groups DROP CONSTRAINT groups_pkey;
ALTER TABLE groups ADD PRIMARY KEY (space, channel);
ALTER TABLE group_commits ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
ALTER TABLE group_commits DROP CONSTRAINT group_commits_pkey;
ALTER TABLE group_commits ADD PRIMARY KEY (space, channel, epoch);
ALTER TABLE group_commits ADD FOREIGN KEY (space, channel)
    REFERENCES groups (space, channel) ON DELETE CASCADE;

ALTER TABLE messages ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
DROP INDEX messages_channel;
CREATE INDEX messages_channel ON messages (space, channel, id);

-- A device keeps packages per space: each space's engine holds its own
-- package secrets, so a package claimed in one space must be one that
-- space's engine published.
ALTER TABLE key_packages ADD COLUMN space BIGINT NOT NULL DEFAULT 0;
DROP INDEX key_packages_device;
DROP INDEX key_packages_one_last_resort;
CREATE INDEX key_packages_device ON key_packages (space, device_key, last_resort, id);
CREATE UNIQUE INDEX key_packages_one_last_resort ON key_packages (space, device_key) WHERE last_resort;
