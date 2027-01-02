-- One number ends sending tokens, and no allowance is left for what was done on
-- a connection that said no account.
DELETE FROM tokens_ended WHERE id = 2;
ALTER TABLE tokens_ended DROP CONSTRAINT tokens_ended_id_check;
ALTER TABLE tokens_ended ADD CONSTRAINT tokens_ended_id_check CHECK (id = 1);
DELETE FROM allowances WHERE what BETWEEN 20 AND 25;
