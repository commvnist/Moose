-- What a device signed in to an account said of it here, since a document
-- alone may be signed by whoever holds a copy of the identity key. Public:
-- the account's own devices read it before they delete what they keep, or
-- take another address.

-- The devices the person removed, each named by its "Remove" button. Never
-- filled from a document: one that leaves a device out only signs it out.
CREATE TABLE removed_devices (
    identity_key BYTEA NOT NULL,
    device_key BYTEA NOT NULL,
    PRIMARY KEY (identity_key, device_key)
);

-- Where the person moved the account, or kept it, and the version of the
-- document that did.
CREATE TABLE announced_moves (
    identity_key BYTEA PRIMARY KEY,
    address TEXT NOT NULL,
    version BIGINT NOT NULL
);

-- The devices that a document stored by a device signed in to the account
-- left out. One that a document only brought here left out isn't listed:
-- the account's devices offer to erase only these.
CREATE TABLE signed_out_devices (
    identity_key BYTEA NOT NULL,
    device_key BYTEA NOT NULL,
    PRIMARY KEY (identity_key, device_key)
);
