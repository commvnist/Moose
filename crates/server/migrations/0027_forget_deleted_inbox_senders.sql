-- Deleted inbox items keep only their ids: the senders of items deleted
-- before servers forgot them are replaced by random bytes, as a deletion
-- now does.
UPDATE inbox_items
SET sender = sha256(convert_to(gen_random_uuid()::text || id::text, 'UTF8'))
WHERE deleted;
