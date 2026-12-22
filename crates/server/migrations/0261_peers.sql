-- The keys of the other servers this one deals with, as their cards last
-- gave them, so that the owner is told when one changes, also over a
-- restart. `read_at`: when that card was read. `changed_at`: when a card
-- first gave this key in place of another; null for the first one known.
CREATE TABLE peers (
    domain TEXT PRIMARY KEY,
    server_key BYTEA NOT NULL,
    read_at TIMESTAMPTZ NOT NULL,
    changed_at TIMESTAMPTZ
);
