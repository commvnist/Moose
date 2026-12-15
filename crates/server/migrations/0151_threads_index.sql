-- no-transaction
-- Lists a thread and counts its replies. Partial, so it holds only
-- messages in threads and the count reads it however many top-level
-- messages there are. Built without blocking writes; one statement, since
-- an index built concurrently can't share a transaction with another.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_thread ON messages (space, channel, thread, id) WHERE thread <> 0;
