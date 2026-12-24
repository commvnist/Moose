-- The key the old hub of a failover had when the failover landed: from a week
-- on, whether it is back is told by that key, not by whoever has the domain
-- by then. Null where its card was never read, or another key was since.
ALTER TABLE failover_notices ADD COLUMN server_key BYTEA;
UPDATE failover_notices n SET server_key = p.server_key
FROM peers p WHERE p.domain = n.domain AND (p.changed_at IS NULL OR p.changed_at <= n.created_at);
-- When it was last seen back since then, for this server's owner.
ALTER TABLE failover_notices ADD COLUMN back_at TIMESTAMPTZ;
