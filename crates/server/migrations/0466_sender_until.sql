-- Until when a community's text, sent signed in where nothing asks to see
-- who sent it for longer, keeps its sending device; null for the rest.
ALTER TABLE messages ADD COLUMN sender_until BIGINT;
