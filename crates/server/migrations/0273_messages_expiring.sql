-- no-transaction
-- The messages due next, for the hourly sweep. One statement, built without
-- blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_expiring ON messages (expires_at) WHERE expires_at IS NOT NULL AND deleted_hash IS NULL;
