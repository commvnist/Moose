-- The order in which this server first took a document that listed each of
-- an account's devices. A document's own dates and order are signed by
-- whoever holds the identity key, so they show nothing. The devices of one
-- document share a turn: those an account had before this table, and those
-- it came here with. A row is never taken back or given a later turn, so a
-- device taken off the account and listed again keeps its place.
CREATE TABLE listed_devices (
    identity_key BYTEA NOT NULL,
    device_key BYTEA NOT NULL,
    turn BIGINT NOT NULL,
    -- It took itself off the account, and showed that it held its key.
    left_itself BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (identity_key, device_key)
);
