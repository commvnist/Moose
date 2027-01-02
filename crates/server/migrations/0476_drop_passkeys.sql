-- An account signs in with its password and account code, or with its
-- recovery key. Passkeys are gone, and the handle that named it to them.
DROP TABLE passkeys;
ALTER TABLE home_accounts DROP COLUMN user_handle;
