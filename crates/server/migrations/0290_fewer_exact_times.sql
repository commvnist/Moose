-- Days instead of exact times where nothing needs more: when a session was
-- last used and so when it lapses, when a key package was handed out, and
-- when an account last signed in from a place. A version before this one
-- goes on writing exact ones, which this server's rules read as well.
UPDATE account_sessions
SET used_at = GREATEST(created_at, date_trunc('day', used_at, 'UTC')),
    expires_at = LEAST(expires_at,
        GREATEST(created_at, date_trunc('day', used_at, 'UTC')) + interval '30 days');
UPDATE claimed_key_packages SET claimed_at = date_trunc('day', claimed_at, 'UTC');
UPDATE sign_in_places SET last_at = date_trunc('day', last_at, 'UTC');
ALTER TABLE claimed_key_packages ALTER COLUMN claimed_at SET DEFAULT date_trunc('day', now(), 'UTC');
-- Handed out for a call, so forgotten as it ends.
ALTER TABLE claimed_key_packages ADD COLUMN call BOOLEAN NOT NULL DEFAULT false;
-- Whether `place` is hashed with the key outside the database as well
-- (places.rs). Those of a version before are, once this one runs.
ALTER TABLE sign_in_places ADD COLUMN sealed BOOLEAN NOT NULL DEFAULT false;
-- The key a session named before it first said which device it is of; mostly
-- that device's own. One that came back by a link was made under a key only
-- for that, which the notice of its sign-in holds until the device shows its
-- own.
ALTER TABLE account_sessions ADD COLUMN made_under BYTEA;
