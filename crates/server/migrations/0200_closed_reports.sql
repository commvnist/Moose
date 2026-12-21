-- A closed report is kept until it would have expired, with who closed it
-- and when, so moderators can see what became of it; one of a message its
-- sender deleted goes with what was kept of the message.
ALTER TABLE reports ADD COLUMN closed_at BIGINT;
ALTER TABLE reports ADD COLUMN closed_by BYTEA CHECK (length(closed_by) = 32);
ALTER TABLE reports ADD CONSTRAINT reports_closed
    CHECK ((closed_at IS NULL) = (closed_by IS NULL));
