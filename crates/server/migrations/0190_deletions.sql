-- People delete their own messages. `delete_tag`: the hash of the secret
-- that shows a message to be its sender's. `deletes`: set on a message
-- that deletes others, what it names (an encoded Deletions), for copies.
-- `deleted_hash`: its sender deleted it, and the row stays for replies in
-- the thread it roots or an open report; the hash its envelope had.
ALTER TABLE messages ADD COLUMN delete_tag BYTEA CHECK (length(delete_tag) = 32);
ALTER TABLE messages ADD COLUMN deletes BYTEA;
ALTER TABLE messages ADD COLUMN deleted_hash BYTEA CHECK (length(deleted_hash) = 32);
