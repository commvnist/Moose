-- The device whose person said who a new sign-in was: one that had been on
-- the account before it, and that signed its answer. The account's other
-- devices aren't asked then.
ALTER TABLE account_notices ADD COLUMN answered_by BYTEA;
