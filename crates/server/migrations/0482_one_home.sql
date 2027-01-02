-- An account belongs to this server: it moves to no other, and has one key.
DROP TABLE announced_moves;
DROP TABLE moves_allowed;
DROP TABLE account_member_keys;

-- Every device that is woken has its account here.
ALTER TABLE push_wakes DROP COLUMN home;
