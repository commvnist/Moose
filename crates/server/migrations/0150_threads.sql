-- Server-side indexes of threads and pin lists, so one GetHistory lists a
-- thread or a channel's pin lists. Readers place messages by their sealed
-- content alone. Existing rows read as top-level messages.
ALTER TABLE messages ADD COLUMN thread BIGINT NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN pins BOOLEAN NOT NULL DEFAULT false;
