-- An account belongs to this server: it moves to no other, and has one key.
DROP TABLE announced_moves;
DROP TABLE moves_allowed;
DROP TABLE account_member_keys;

-- Every device that is woken has its account here.
ALTER TABLE push_wakes DROP COLUMN home;

-- Only asked as an account was to move.
ALTER TABLE listed_devices DROP COLUMN left_itself;

-- Every conversation is on this server.
ALTER TABLE account_settings DROP COLUMN dms_at_home;
