-- no-transaction
-- Lists a channel's pin lists, newest first, without reading its other
-- messages. One statement, built without blocking writes.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_pin_lists ON messages (space, channel, id) WHERE pins;
