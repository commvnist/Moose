-- The device that signed a session in, so removing that device can end
-- its sessions. Null for sessions made before devices were named.
ALTER TABLE account_sessions ADD COLUMN device_key BYTEA;
