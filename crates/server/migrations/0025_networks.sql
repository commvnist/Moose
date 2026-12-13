-- The servers each conversation hosted here names to keep copies of it
-- (ReplicaSet), as its log says while it is hosted here: rewritten with
-- each such entry, and emptied when it moves away. Only an index for the
-- network peers that ask which conversations to copy; each copy is checked
-- against the log itself.
CREATE TABLE space_replicas (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    domain TEXT NOT NULL,
    PRIMARY KEY (space, domain)
);
CREATE INDEX space_replicas_domain ON space_replicas (domain);
-- The newest list of the network this server joined, as signed by its
-- keeper (servers.proto's Network) and last read from it, so a restart
-- while the keeper is down keeps the network.
CREATE TABLE network_lists (
    id TEXT PRIMARY KEY,
    signed BYTEA NOT NULL,
    version BIGINT NOT NULL,
    read_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- How long each refusal of a copy is kept: a week for a lasting reason (a
-- conversation past this server's bounds, a log that isn't the one named),
-- an hour for a log this server's version doesn't replay, which a newer
-- version may. A member asking is answered with it for at most an hour.
ALTER TABLE move_refusals ADD COLUMN kept_seconds INTEGER NOT NULL DEFAULT 3600;
