-- Pushes for phones that keep a line of their own open to this server
-- (push_line.rs), until the phone says it has them, a day at most. One for
-- each place (a wake token's id, or empty for this server) and kind: the
-- newest, under an id that is new each time.
CREATE TABLE push_waiting (
    session BYTEA NOT NULL REFERENCES push_subscriptions (session) ON DELETE CASCADE ON UPDATE CASCADE,
    place BYTEA NOT NULL,
    kind TEXT NOT NULL,
    id BYTEA NOT NULL UNIQUE CHECK (length(id) = 16),
    at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (session, place, kind)
);
CREATE INDEX push_waiting_at ON push_waiting (at);
-- Such a subscription's endpoint names the SHA-256 of the line's token. Only
-- one can have it: else whoever got hold of a token could put a second one,
-- with keys of their own, in the place of the phone's.
CREATE UNIQUE INDEX push_subscriptions_line ON push_subscriptions (endpoint) WHERE endpoint LIKE 'moose-line:%';
