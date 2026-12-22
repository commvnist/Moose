-- When the server deletes its copy of a message, Unix seconds: its
-- server_time and the lifetime its sender gave it, up to the full hour.
-- Null: it stays.
ALTER TABLE messages ADD COLUMN expires_at BIGINT;
