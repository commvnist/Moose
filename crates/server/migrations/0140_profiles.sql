-- Each home account's profile (picture, status line, description), sealed
-- on the account's devices under a profile key the server never sees: it
-- reaches only those the account's messages reach. Padded by the app to
-- one size, so its length says nothing of what it holds.
CREATE TABLE profiles (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    sealed BYTEA NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
