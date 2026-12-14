-- Nonces of requests members' homes relayed here from their devices, each
-- taken once: kept past the time the request could be accepted.
CREATE TABLE relay_nonces (
    nonce BYTEA PRIMARY KEY CHECK (length(nonce) = 16),
    until TIMESTAMPTZ NOT NULL
);
CREATE INDEX relay_nonces_until ON relay_nonces (until);
