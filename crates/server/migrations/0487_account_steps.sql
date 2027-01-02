-- An account is a chain of signed steps, which says what devices it has and
-- what its ways in are. No key is shared by its devices, and no document is
-- signed by one. An account from before has no such chain and can't go on.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM home_accounts) THEN
        RAISE EXCEPTION 'this version of Moose keeps accounts in another way and can''t take over those of an earlier one: start with an empty database';
    END IF;
END
$$;

-- Everybody whose chain is here: with an account, or a bot's.
CREATE TABLE account_chains (
    account BYTEA PRIMARY KEY CHECK (length(account) = 32),
    -- When it last changed or signed in, by the day.
    seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- The SHA-256 of the door their app last came through.
    door_known BYTEA
);

CREATE TABLE account_steps (
    account BYTEA NOT NULL REFERENCES account_chains ON DELETE CASCADE,
    number INT NOT NULL CHECK (number >= 0),
    signed BYTEA NOT NULL,
    PRIMARY KEY (account, number)
);

ALTER TABLE home_accounts DROP CONSTRAINT home_accounts_identity_key_fkey;
ALTER TABLE home_accounts ADD CONSTRAINT home_accounts_identity_key_fkey
    FOREIGN KEY (identity_key) REFERENCES account_chains;
DROP TABLE identity_rotations;
DROP TABLE listed_devices;
DROP TABLE removed_devices;
DROP TABLE signed_out_devices;
DROP TABLE identities;

-- A sign-in is a device's, which showed that it holds its key: one a device.
ALTER TABLE account_sessions
    DROP COLUMN proved_device,
    DROP COLUMN made_under,
    DROP COLUMN linked_by,
    ALTER COLUMN device_key SET NOT NULL,
    ADD UNIQUE (name, device_key);

-- The password or the recovery key alone lets somebody read what a new device
-- needs to add itself, and send the step that does so.
CREATE TABLE tickets (
    token_hash BYTEA PRIMARY KEY CHECK (length(token_hash) = 32),
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);

-- What was done to an account, by the step that did it. Every device that was
-- listed before is told, but for the one that did it.
DROP TABLE account_notices_seen;
DROP TABLE account_notices;
CREATE TABLE account_notices (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    kind TEXT NOT NULL,
    step INT NOT NULL,
    -- Whose step it is, and the device it added, where it did.
    by_device BYTEA NOT NULL,
    device_key BYTEA,
    at TIMESTAMPTZ NOT NULL DEFAULT now(),
    answered_by BYTEA,
    UNIQUE (name, step)
);
CREATE TABLE account_notices_seen (
    notice BIGINT NOT NULL REFERENCES account_notices ON DELETE CASCADE,
    device_key BYTEA NOT NULL,
    PRIMARY KEY (notice, device_key)
);

-- The chain says whose recovery key it is. Beside the one that counts may be
-- one that waits for its day.
DROP TABLE account_wraps;
CREATE TABLE account_wraps (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    way TEXT NOT NULL CHECK (way IN ('password', 'recovery', 'waiting')),
    sealed BYTEA NOT NULL,
    PRIMARY KEY (name, way)
);

-- Whether its person ordered the deletion: then its devices delete what they
-- kept, and else they go on opening it.
ALTER TABLE closed_identities ADD COLUMN ordered BOOLEAN NOT NULL DEFAULT false;
