-- no-transaction
-- Whether a space holds messages that disappear, asked before an app that
-- knows of none may write there. One statement, built without blocking
-- writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_expiring_by_space ON messages (space) WHERE expires_at IS NOT NULL AND deleted_hash IS NULL;
