-- Keyring requests and answers: sealed like texts, but sent by any reader
-- (members of a read-only channel ask for history too). Clients show no
-- text from a control message.
ALTER TABLE messages ADD COLUMN control boolean NOT NULL DEFAULT false;
