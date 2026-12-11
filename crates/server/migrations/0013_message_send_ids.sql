-- The id a device chose for a text, the same on every try of it, so a
-- try whose answer was lost is stored once.
ALTER TABLE messages ADD COLUMN send_id BYTEA CHECK (length(send_id) = 16);
CREATE UNIQUE INDEX messages_send_id ON messages (space, sender_device, send_id)
    WHERE send_id IS NOT NULL;
