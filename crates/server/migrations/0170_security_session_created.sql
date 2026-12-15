-- When each account session was made, so it ends a fixed time after,
-- however often it is used. Sessions made before this count from now.
ALTER TABLE account_sessions ADD COLUMN created_at TIMESTAMPTZ NOT NULL DEFAULT now();
