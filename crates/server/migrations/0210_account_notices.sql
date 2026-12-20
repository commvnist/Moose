-- What every session of an account is told until it answers: the account's
-- password was changed. `session` is the one that did it (its token's
-- hash), which isn't told. `device_key` is the device it said it was.
CREATE TABLE account_notices (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    kind TEXT NOT NULL,
    session BYTEA NOT NULL,
    device_key BYTEA,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX account_notices_name ON account_notices (name);

-- Answers count for the session that gave them only: whoever took an
-- account over must not be able to answer for the person it belongs to.
CREATE TABLE account_notices_seen (
    notice BIGINT NOT NULL REFERENCES account_notices ON DELETE CASCADE,
    session BYTEA NOT NULL REFERENCES account_sessions (token_hash) ON DELETE CASCADE,
    PRIMARY KEY (notice, session)
);
