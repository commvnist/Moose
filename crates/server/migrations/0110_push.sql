-- Content-free push (design 0011). This server's VAPID key, made on the
-- first start.
CREATE TABLE push_vapid (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    secret BYTEA NOT NULL CHECK (length(secret) = 32)
);

-- Each account session's Web Push subscription; gone with the session.
CREATE TABLE push_subscriptions (
    session BYTEA PRIMARY KEY REFERENCES account_sessions (token_hash) ON DELETE CASCADE,
    endpoint TEXT NOT NULL CHECK (length(endpoint) <= 2048),
    p256dh BYTEA NOT NULL CHECK (length(p256dh) = 65),
    auth BYTEA NOT NULL CHECK (length(auth) = 16),
    updated_at TIMESTAMPTZ NOT NULL
);

-- Wake tokens a session gave servers: the token's id and its SHA-256,
-- never the token.
CREATE TABLE push_tokens (
    id BYTEA PRIMARY KEY CHECK (length(id) = 8),
    hash BYTEA NOT NULL CHECK (length(hash) = 32),
    session BYTEA NOT NULL REFERENCES account_sessions (token_hash) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX push_tokens_session ON push_tokens (session, created_at);
