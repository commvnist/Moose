-- The devices to wake, through their homes, when a message in a space here
-- should notify them (design 0003): one row per device and space, renewed
-- on each connection, deleted 30 days after its last renewal or when the
-- home says its token is gone.
CREATE TABLE push_wakes (
    space BIGINT NOT NULL,
    device BYTEA NOT NULL CHECK (length(device) = 32),
    home TEXT NOT NULL,
    token BYTEA NOT NULL CHECK (length(token) = 40),
    level SMALLINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (space, device)
);
CREATE INDEX push_wakes_updated ON push_wakes (updated_at);
CREATE INDEX push_wakes_token ON push_wakes (token);
