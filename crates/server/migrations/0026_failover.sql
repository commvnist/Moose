-- Failing a conversation over to a replica while its hub is out of reach.
--
-- When the follower of a replica here last found its hub out of reach,
-- after it had answered (null while it answers): a member's failover to
-- the replica is taken once its hub has been out of reach this long.
ALTER TABLE spaces ADD COLUMN hub_unreachable_since TIMESTAMPTZ;
-- The highest message id a replica held when a failover landed it here:
-- what its old hub stored after that, the old hub's side sends again.
ALTER TABLE spaces ADD COLUMN failed_over_through BIGINT;
-- The side of a split that won against this server's copy of a
-- conversation (an encoded Superseded: its hub, its id there, its entries
-- after the split), and when this server learned of it: writes here are
-- refused from then on, and what it stored besides the log is deleted a
-- week after.
ALTER TABLE spaces ADD COLUMN superseded BYTEA;
ALTER TABLE spaces ADD COLUMN superseded_at TIMESTAMPTZ;
-- At the hub a failover moved a conversation to: the old hub's side of
-- the split (an encoded LostBranch of its entries after the split), as it
-- answered when it gave way. Members are held to what it narrows until
-- they carry it into the log.
ALTER TABLE spaces ADD COLUMN lost_side BYTEA;
-- The servers a failover that landed here is yet to be told to (its old
-- hub, and those its log names as members' homes or keeping copies), and
-- when each is asked again; given up a week after the failover.
CREATE TABLE failover_notices (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    domain TEXT NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0,
    next_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (space, domain)
);
CREATE INDEX failover_notices_due ON failover_notices (next_at);
-- At a conversation's hub: the spans of time each server the log names
-- asked about it (`/v1/peer/heads`, which a replica's follower asks every
-- second), one row from its first request after a minute's silence to its
-- latest, noted to within 10 seconds. An old hub told of a failover
-- within a week of the conversation's last move takes it only where no
-- other member's home reached it meanwhile. Deleted 15 days on.
CREATE TABLE peer_contact (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    domain TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    last_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (space, domain, started_at)
);
