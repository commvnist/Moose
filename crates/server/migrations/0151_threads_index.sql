-- no-transaction
-- Lists a thread and counts its replies. Built without blocking writes;
-- one statement, since an index built concurrently can't share a
-- transaction with another.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_thread ON messages (space, channel, thread, id);
