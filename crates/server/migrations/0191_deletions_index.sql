-- no-transaction
-- Finds the few messages kept for replies or a report after their senders
-- deleted them. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_deleted ON messages (space, id) WHERE deleted_hash IS NOT NULL;
