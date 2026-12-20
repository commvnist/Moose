-- no-transaction
-- A channel's deletions after a message, in any thread: what a device that
-- was away asks for. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_deletes ON messages (space, channel, id) WHERE deletes IS NOT NULL;
