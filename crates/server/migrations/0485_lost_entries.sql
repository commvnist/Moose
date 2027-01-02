-- Changes that the log lost as the server was put back to an older state, as
-- members' apps handed them in after the log had gone on without them. Whoever
-- owns the community decides what becomes of them.
CREATE TABLE lost_entries (
    space BIGINT NOT NULL,
    hash BYTEA NOT NULL CHECK (length(hash) = 32),
    sequence BIGINT NOT NULL,
    entry BYTEA NOT NULL,
    giver BYTEA NOT NULL,
    given_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, hash)
);
