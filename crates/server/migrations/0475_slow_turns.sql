-- Who wrote where slow mode is on, for as long as it holds them back
-- (delivery/slow.rs): a mark of the member and the channel, whose key isn't
-- in the database, when they wrote there and when they may again.
CREATE TABLE slow_turns (
    mark BYTEA PRIMARY KEY,
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    wrote_at BIGINT NOT NULL,
    ends_at BIGINT NOT NULL
) WITH (fillfactor = 70);
CREATE INDEX slow_turns_channel ON slow_turns (space, channel);

-- No sender is kept for a while only: those that were are let go of now.
UPDATE messages SET sender_device = '', send_id = NULL WHERE sender_until IS NOT NULL;
DROP INDEX messages_sender_until;
ALTER TABLE messages DROP COLUMN sender_until;
-- Slow mode alone looked texts up by their sender.
DROP INDEX messages_sender_time;
