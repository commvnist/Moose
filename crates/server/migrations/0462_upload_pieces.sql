-- How far an upload sent in pieces has come: the end of the last piece that is
-- written out whole.
ALTER TABLE blobs ADD COLUMN received BIGINT NOT NULL DEFAULT 0;
