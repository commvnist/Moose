-- Failing this server's own community (space 0) over to a server keeping
-- its copy. Space 0 has no row in `spaces`, so the side of a split that
-- won against it (an encoded Superseded, as `spaces.superseded` holds for
-- a numbered space) is kept here: writes to space 0 are refused from then
-- on, as once its log moved it.
CREATE TABLE founding_superseded (
    space BIGINT PRIMARY KEY CHECK (space = 0),
    superseded BYTEA NOT NULL
);

-- Spans of contact with space 0, as `peer_contact` keeps them for a
-- numbered space, which it can't hold for want of a `spaces` row: a
-- failover of space 0 is checked against them as any old hub's is.
CREATE TABLE founding_contact (
    space BIGINT NOT NULL CHECK (space = 0),
    domain TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    last_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (space, domain, started_at)
);
