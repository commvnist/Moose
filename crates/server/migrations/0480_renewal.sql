-- A renewal gives an account a new vault key, password and account code in one
-- request, and takes devices off it. It needs the password or the recovery
-- key, so no password waits here for somebody to object.
DROP TABLE password_requests;
DROP TABLE server_alive;
ALTER TABLE home_accounts DROP COLUMN device_removed_at;
ALTER TABLE account_notices DROP COLUMN asked;

-- The vault key sealed to each device that the account had at its last
-- renewal.
CREATE TABLE device_wraps (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    device_key BYTEA NOT NULL CHECK (length(device_key) = 32),
    sealed BYTEA NOT NULL,
    PRIMARY KEY (name, device_key)
);
