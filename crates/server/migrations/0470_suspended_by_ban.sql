-- Whether the account is suspended because its person was banned from this
-- server's community: then it ends with the ban. One that the operator
-- suspended stays so.
ALTER TABLE home_accounts ADD COLUMN suspended_by_ban BOOLEAN NOT NULL DEFAULT false;
