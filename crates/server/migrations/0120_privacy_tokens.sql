-- Sealed sending (decision record 0006): the server's POPRF token key,
-- made on the first start (the core's tokens module), and the tokens
-- spent, by the SHA-256 of their input, kept for the period a token is
-- accepted in (its own and the next) and deleted after.
CREATE TABLE token_key (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    secret BYTEA NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE spent_tokens (
    hash BYTEA PRIMARY KEY CHECK (length(hash) = 32),
    period BIGINT NOT NULL
);
CREATE INDEX spent_tokens_period ON spent_tokens (period);
