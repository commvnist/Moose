-- What a device signed in to an account said of it here, since a document
-- alone may be signed by whoever holds a copy of the identity key. Public:
-- the account's own devices read it before they delete what they keep, or
-- follow a new address.
CREATE TABLE removed_devices (
    identity_key BYTEA NOT NULL,
    device_key BYTEA NOT NULL,
    PRIMARY KEY (identity_key, device_key)
);

CREATE TABLE announced_moves (
    identity_key BYTEA PRIMARY KEY,
    address TEXT NOT NULL
);

-- The accounts whose removals made before this table are still to be put in
-- it, by the server's hourly pass: SQL can't read the documents.
CREATE TABLE earlier_removals AS SELECT name FROM home_accounts;
