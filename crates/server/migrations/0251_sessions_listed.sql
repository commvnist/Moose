-- What a person is shown of their own sessions, to spot one that isn't
-- theirs: a number to end it by, and when it was last used.
ALTER TABLE account_sessions ADD COLUMN id BIGSERIAL UNIQUE;
ALTER TABLE account_sessions ADD COLUMN used_at TIMESTAMPTZ NOT NULL DEFAULT now();
-- Each use set the end 30 days on, except near the 90 days from the making.
UPDATE account_sessions
SET used_at = GREATEST(created_at, LEAST(now(), expires_at - interval '30 days'));

-- When this server first took each: a sign-in by one that was here before
-- it is the person's own. Those from before this column count as old.
ALTER TABLE listed_devices ADD COLUMN listed_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity';
ALTER TABLE listed_devices ALTER COLUMN listed_at SET DEFAULT now();
