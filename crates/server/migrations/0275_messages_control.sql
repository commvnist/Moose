-- no-transaction
-- The rows that carry keys and show nothing, read apart from what people
-- wrote. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_control ON messages (space, channel, id) WHERE control;
