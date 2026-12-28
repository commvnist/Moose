-- no-transaction
-- Finds the message a deletion names where its number doesn't: sent again
-- after a failover, or set aside. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_delete_tag ON messages USING hash (delete_tag) WHERE delete_tag IS NOT NULL;
