-- Accounts whose home is this server, by user name (the part before @).
CREATE TABLE home_accounts (
    name TEXT PRIMARY KEY,
    identity_key BYTEA NOT NULL UNIQUE REFERENCES identities,
    -- Identifies the account to passkeys (WebAuthn user handle).
    user_handle BYTEA NOT NULL UNIQUE,
    -- The OPAQUE registration record, when the account has a password.
    opaque_record BYTEA,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE passkeys (
    credential_id BYTEA PRIMARY KEY,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    passkey JSONB NOT NULL,       -- public key and counter, as webauthn-rs stores them
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX passkeys_name ON passkeys (name);

-- Encrypted items: the server cannot read them. Each write names the
-- version it replaces, so concurrent writers cannot lose each other's work.
CREATE TABLE vault_items (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    item TEXT NOT NULL,
    ciphertext BYTEA NOT NULL,
    version BIGINT NOT NULL CHECK (version > 0),
    PRIMARY KEY (name, item)
);

-- Signed-in account sessions, by the SHA-256 of their bearer token.
CREATE TABLE account_sessions (
    token_hash BYTEA PRIMARY KEY,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX account_sessions_name ON account_sessions (name);

-- Registration and login exchanges in progress: their server-side state,
-- for at most 5 minutes, so any server process can finish them.
CREATE TABLE ceremonies (
    id BYTEA PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT,
    state BYTEA NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

-- Accounts made with each invite, so an invite makes no more accounts
-- than it has uses.
CREATE TABLE account_admissions (
    code_hash BYTEA NOT NULL,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    PRIMARY KEY (code_hash, name)
);
