-- A welcome carries no ratchet tree: the tree its devices join travels
-- beside it, stored once with the commit.
ALTER TABLE group_commits ADD COLUMN tree BYTEA;
ALTER TABLE call_commits ADD COLUMN tree BYTEA;

-- The key packages handed out for each device, by the reference a
-- welcome's entries name them by, so a device is given only its own
-- entries. Kept as long as the commits whose welcomes name them.
CREATE TABLE claimed_key_packages (
    space BIGINT NOT NULL,
    device_key BYTEA NOT NULL,
    reference BYTEA NOT NULL,
    claimed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, device_key, reference)
);
CREATE INDEX claimed_key_packages_claimed_at ON claimed_key_packages (claimed_at);
