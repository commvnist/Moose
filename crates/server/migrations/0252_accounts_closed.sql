-- Accounts the server's operator suspended: no session is made for one,
-- and none of its devices signs in here.
ALTER TABLE home_accounts ADD COLUMN suspended_at TIMESTAMPTZ;

-- Names of deleted accounts. Nobody else gets one, since what is sent to
-- the name is meant for the person who had it. No key is kept with it.
CREATE TABLE closed_names (
    name TEXT PRIMARY KEY,
    closed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The SHA-256 of each identity key a deleted account ever had here, so that
-- none of them makes an account or signs in here again, and what one signs
-- from then on isn't taken from others either.
CREATE TABLE closed_identities (
    key_hash BYTEA PRIMARY KEY CHECK (length(key_hash) = 32),
    closed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The member keys an account showed when it made this server its home, under
-- which it took part here before and still does. What the operator does to
-- the account goes for them too.
CREATE TABLE account_member_keys (
    member_key BYTEA PRIMARY KEY CHECK (length(member_key) = 32),
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX account_member_keys_name ON account_member_keys (name);

-- When the word that a device was removed, or where the person moved, lapses:
-- of a deleted account, whose devices may still have to hear it. Null: with
-- the account.
ALTER TABLE removed_devices ADD COLUMN lapses_at TIMESTAMPTZ;
ALTER TABLE announced_moves ADD COLUMN lapses_at TIMESTAMPTZ;

-- A device goes on opening what it keeps after its account here was deleted,
-- unless its person had it delete that: its share stays, naming nobody.
ALTER TABLE device_locks ALTER COLUMN name DROP NOT NULL;
ALTER TABLE device_locks DROP CONSTRAINT device_locks_name_fkey;
ALTER TABLE device_locks ADD CONSTRAINT device_locks_name_fkey
    FOREIGN KEY (name) REFERENCES home_accounts ON DELETE SET NULL ON UPDATE CASCADE;
