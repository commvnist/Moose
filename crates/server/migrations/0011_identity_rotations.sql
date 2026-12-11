-- Each key change made at this home: the statement its recovery key
-- signed, served by the old key so a device of it that was offline during
-- the change can learn of it. Public, as the statement itself is.
CREATE TABLE identity_rotations (
    old_identity_key BYTEA PRIMARY KEY CHECK (length(old_identity_key) = 32),
    statement BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
