-- Marks a message that changes what its thread's root shows in a list, so a
-- list asks for those of many threads at once.
ALTER TABLE messages ADD COLUMN headline BOOLEAN NOT NULL DEFAULT false;
