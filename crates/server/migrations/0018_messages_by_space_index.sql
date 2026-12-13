-- no-transaction
-- A conversation moved here keeps its messages' ids, which may equal ids
-- this server gave messages of other spaces, so a message is known by its
-- space and id together. Built without blocking writes; the next migration
-- makes it the key. One statement: an index built concurrently can't share
-- a transaction with another.
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS messages_space_id ON messages (space, id);
