-- When this server learned of a failover.
ALTER TABLE takeovers ADD COLUMN at TIMESTAMPTZ NOT NULL DEFAULT now();
-- Messages a copy held that its conversation's hub, one that took it over,
-- doesn't have (aside.rs), keep their row with id and channel negated: shown
-- to nobody, and deleted a week after this, or not for that where it is null.
ALTER TABLE messages ADD COLUMN aside_at TIMESTAMPTZ;
