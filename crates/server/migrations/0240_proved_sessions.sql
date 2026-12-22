-- The device key a session showed that it holds, by a signature with it. A
-- sign-in only names `device_key`, which is public, so the session counts as
-- that device's only while both are the same: naming another key ends it.
ALTER TABLE account_sessions ADD COLUMN proved_device BYTEA;
