-- Messages are keyed by space and id (see 0018): a moved conversation's
-- messages keep the ids their first server gave them. What refers to a
-- message names its space too.
ALTER TABLE keyring_answers DROP CONSTRAINT keyring_answers_message_id_fkey;
ALTER TABLE blobs DROP CONSTRAINT blobs_message_fkey;
ALTER TABLE messages DROP CONSTRAINT messages_pkey;
ALTER TABLE messages ADD CONSTRAINT messages_pkey PRIMARY KEY USING INDEX messages_space_id;

-- Claims made before this migration have no space; a claim lasts five
-- minutes, so such a row stops no later claim (it matches none).
ALTER TABLE keyring_answers ADD COLUMN space BIGINT;
ALTER TABLE keyring_answers DROP CONSTRAINT keyring_answers_pkey;
CREATE UNIQUE INDEX keyring_answers_space_message ON keyring_answers (space, message_id);
-- Checked for rows written from now on; earlier rows met the old key.
ALTER TABLE keyring_answers ADD FOREIGN KEY (space, message_id)
    REFERENCES messages (space, id) ON DELETE CASCADE NOT VALID;
ALTER TABLE blobs ADD FOREIGN KEY (space, message)
    REFERENCES messages (space, id) ON DELETE SET NULL (message) NOT VALID;
