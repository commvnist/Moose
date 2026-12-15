-- no-transaction
-- Slow mode finds a member's last message in a channel by its devices.
-- Built without blocking writes, so alone in its migration.
CREATE INDEX CONCURRENTLY IF NOT EXISTS messages_sender_time
    ON messages (space, channel, sender_device, server_time);
