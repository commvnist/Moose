-- A sign-in's token lasts 30 days, however much it is used. A device that
-- showed its key gets a new one in the same row by a fresh signature, up to
-- 180 days after it was last used. Those from before end when they did.
UPDATE account_sessions SET expires_at = LEAST(expires_at, created_at + interval '90 days');

-- When the person signed in. `created_at` is moved on with each new token: a
-- version up to 0.15.2, gone back to, ends a sign-in 90 days after that,
-- which is then never before its own `expires_at`.
ALTER TABLE account_sessions ADD COLUMN signed_in_at TIMESTAMPTZ NOT NULL DEFAULT now();
UPDATE account_sessions SET signed_in_at = created_at;

-- They follow the row to its new token.
ALTER TABLE push_subscriptions DROP CONSTRAINT push_subscriptions_session_fkey;
ALTER TABLE push_subscriptions ADD CONSTRAINT push_subscriptions_session_fkey
    FOREIGN KEY (session) REFERENCES account_sessions (token_hash) ON DELETE CASCADE ON UPDATE CASCADE;
ALTER TABLE push_tokens DROP CONSTRAINT push_tokens_session_fkey;
ALTER TABLE push_tokens ADD CONSTRAINT push_tokens_session_fkey
    FOREIGN KEY (session) REFERENCES account_sessions (token_hash) ON DELETE CASCADE ON UPDATE CASCADE;

-- The device that linked this one.
ALTER TABLE account_sessions ADD COLUMN linked_by BYTEA;

-- When a device was last taken off the account, whoever did it: no new
-- password is asked for from a signed-in device for 30 days after. No date
-- was kept before, so those that ever had one taken off count from now.
ALTER TABLE home_accounts ADD COLUMN device_removed_at TIMESTAMPTZ;
UPDATE home_accounts a SET device_removed_at = now()
WHERE EXISTS (SELECT 1 FROM removed_devices r WHERE r.identity_key = a.identity_key)
   OR EXISTS (SELECT 1 FROM signed_out_devices s WHERE s.identity_key = a.identity_key);

-- When, also for what a version up to 0.15.2, gone back to, takes off.
ALTER TABLE removed_devices ADD COLUMN at TIMESTAMPTZ NOT NULL DEFAULT now();
ALTER TABLE signed_out_devices ADD COLUMN at TIMESTAMPTZ NOT NULL DEFAULT now();

-- A new password that a signed-in device asked for, without the old one. It
-- counts from `due_at`, unless anyone with a way in objects before.
CREATE TABLE password_requests (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    -- SHA-256 of the keys and the password the account had, which a version
    -- up to 0.15.2, gone back to, changes without ending this (came_back.rs).
    instead_of BYTEA NOT NULL,
    device_key BYTEA NOT NULL,
    record BYTEA NOT NULL,
    wrapped BYTEA NOT NULL,
    asked_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    due_at TIMESTAMPTZ NOT NULL
);
-- A notice written for an app that knows of no such request: it reads as a
-- changed password.
ALTER TABLE account_notices ADD COLUMN asked BOOLEAN NOT NULL DEFAULT false;

-- When this server last ran, so that the time it didn't isn't counted.
CREATE TABLE server_alive (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    at TIMESTAMPTZ NOT NULL
);

-- The server an account may move to, for a day, by the device whose person
-- showed a way in.
CREATE TABLE moves_allowed (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    device_key BYTEA NOT NULL,
    host TEXT NOT NULL,
    until TIMESTAMPTZ NOT NULL
);
