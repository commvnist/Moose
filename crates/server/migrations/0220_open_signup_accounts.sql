-- How an account was made: by open sign-up (COMVOIP_OPEN_SIGNUP), or
-- otherwise (an invite, the setup link, a move). Accounts made before this
-- column count as otherwise.
ALTER TABLE home_accounts ADD COLUMN open_signup BOOLEAN NOT NULL DEFAULT false;
