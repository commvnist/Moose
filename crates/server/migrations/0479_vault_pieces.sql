-- The vault lies here in pieces of one size under random names, so that
-- nothing tells which items it has or how long each is.
DROP TABLE vault_items;

-- Rises with each change of the vault. A change names the one it was made
-- from, so two devices never lose each other's.
CREATE TABLE vault_versions (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    version BIGINT NOT NULL CHECK (version > 0)
);

CREATE TABLE vault_pieces (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    piece BYTEA NOT NULL CHECK (length(piece) = 16),
    sealed BYTEA NOT NULL CHECK (length(sealed) = 16424),
    -- The vault's version that it came with.
    version BIGINT NOT NULL,
    PRIMARY KEY (name, piece)
);
-- Sealed bytes don't get smaller.
ALTER TABLE vault_pieces ALTER COLUMN sealed SET STORAGE EXTERNAL;

-- The vault key, sealed for each way into the account, and the recovery
-- key's word on whose it is.
CREATE TABLE account_wraps (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    way TEXT NOT NULL CHECK (way IN ('password', 'recovery', 'said')),
    sealed BYTEA NOT NULL,
    -- The recovery key that the account had as this was stored.
    recovery_key BYTEA,
    PRIMARY KEY (name, way)
);
