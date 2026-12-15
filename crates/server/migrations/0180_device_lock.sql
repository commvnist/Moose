-- Remote wipe: a share of each locked device's storage key wrap, released
-- only to that device's unlock proof (each way's SHA-256 of its `auth`),
-- and deleted when the device is removed, the account's keys change, or
-- ten wrong proofs were tried since the share was stored. At most two rows
-- per device: its current share and one being changed to.
CREATE TABLE device_locks (
    id BYTEA PRIMARY KEY,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    device_key BYTEA NOT NULL,
    share BYTEA NOT NULL,
    auth_hashes BYTEA[] NOT NULL,
    failures INT NOT NULL DEFAULT 0
);

CREATE INDEX device_locks_device ON device_locks (name, device_key);
