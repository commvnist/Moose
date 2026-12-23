-- Servers not told this one's door that would be once someone here opens a
-- copy they are in: `moosed private-check` names them so.
ALTER TABLE doors ADD COLUMN unopened BOOLEAN NOT NULL DEFAULT false;
