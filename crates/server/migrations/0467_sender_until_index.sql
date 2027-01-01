-- no-transaction
-- Finds the senders that are due to be forgotten. One statement, built
-- without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_sender_until ON messages (sender_until) WHERE sender_until IS NOT NULL;
