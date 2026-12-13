-- This server's Ed25519 key, made on the first start: it signs the
-- server's card and the call tickets it issues for calls held elsewhere.
CREATE TABLE server_key (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    seed BYTEA NOT NULL CHECK (length(seed) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Which server's call service each call uses: '' for this one, else the
-- domain the first device to join named. Kept while anyone is in the
-- call, and for a while after it is named so the devices given it can
-- arrive; then the call has ended and the next one is named afresh.
-- `ticketed`: a device other than the one that named it was sent there,
-- so the naming device may no longer name another.
CREATE TABLE call_servers (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    via TEXT NOT NULL,
    named_by BYTEA NOT NULL,
    named_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    ticketed BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (space, channel)
);

-- Devices in a call held on another server, as each says of itself.
CREATE TABLE call_presence (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    device BYTEA NOT NULL,
    identity BYTEA NOT NULL,
    seen_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (space, channel, device),
    FOREIGN KEY (space, channel) REFERENCES call_servers (space, channel) ON DELETE CASCADE
);

-- Who is in a call held on another server is kept with the others; such a
-- row is read from devices' presence, never from this server's LiveKit.
ALTER TABLE call_rooms ADD COLUMN via TEXT;

-- Nonces of call tickets redeemed here, until their presentations could
-- no longer be accepted anyway.
CREATE TABLE ticket_nonces (
    nonce BYTEA PRIMARY KEY,
    until TIMESTAMPTZ NOT NULL
);
CREATE INDEX ticket_nonces_until ON ticket_nonces (until);
