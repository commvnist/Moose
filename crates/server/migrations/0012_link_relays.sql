-- The link relay: a signed-in device gives a new device its account
-- through three messages, kept for 5 minutes from the relay's making.
CREATE TABLE link_relays (
    id BYTEA PRIMARY KEY CHECK (length(id) = 16),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- A message is NULL once given, so it is given once.
CREATE TABLE link_messages (
    id BYTEA NOT NULL REFERENCES link_relays (id) ON DELETE CASCADE,
    slot SMALLINT NOT NULL CHECK (slot BETWEEN 1 AND 3),
    message BYTEA CHECK (length(message) <= 4096),
    PRIMARY KEY (id, slot)
);
