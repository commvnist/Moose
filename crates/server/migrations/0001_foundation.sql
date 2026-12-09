-- Identities seen by this server: the newest verified identity document of
-- each identity key, as presented at login or by UpdateIdentity.
CREATE TABLE identities (
    identity_key BYTEA PRIMARY KEY CHECK (length(identity_key) = 32),
    document BYTEA NOT NULL,      -- encoded Signed IdentityDocument
    version BIGINT NOT NULL,      -- only increases
    recovery_key BYTEA NOT NULL,  -- pinned; changes only by signed statement
    address TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX identities_address ON identities (address);

-- The community's signed log. Every row replays from sequence 0; rows are
-- never changed or removed, because the log defines who may read.
CREATE TABLE governance_log (
    sequence BIGINT PRIMARY KEY CHECK (sequence >= 0),
    hash BYTEA NOT NULL UNIQUE,
    entry BYTEA NOT NULL,         -- encoded Signed CommunityEntry
    appended_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The latest attestation of each member.
CREATE TABLE attestations (
    signer BYTEA PRIMARY KEY,
    head_sequence BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    attestation BYTEA NOT NULL    -- encoded Signed Attestation
);

-- Each identity's last network prefix, to extend bans to it. The prefix is
-- cleared after 30 days.
CREATE TABLE member_presence (
    identity_key BYTEA PRIMARY KEY,
    prefix TEXT,
    last_seen TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Prefixes a ban extends to for 30 days: joins from them need an invite
-- created after the ban.
CREATE TABLE ban_prefixes (
    id BIGSERIAL PRIMARY KEY,
    prefix TEXT NOT NULL,
    ban_sequence BIGINT NOT NULL REFERENCES governance_log (sequence),
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX ban_prefixes_prefix ON ban_prefixes (prefix);

-- Single values the server keeps, such as the claim token's hash.
CREATE TABLE server_settings (
    name TEXT PRIMARY KEY,
    value BYTEA NOT NULL
);
