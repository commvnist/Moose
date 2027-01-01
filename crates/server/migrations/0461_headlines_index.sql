-- no-transaction
-- Lists the headlines of threads, newest first, without reading their other
-- messages. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_headlines ON messages (space, channel, thread, id) WHERE headline;
