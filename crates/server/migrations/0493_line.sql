-- A second number beside the one that ends sending tokens: it ends the passes
-- and tokens that are an account's and no space's, where an account was
-- suspended or deleted or a device of it taken off.
ALTER TABLE tokens_ended DROP CONSTRAINT tokens_ended_id_check;
ALTER TABLE tokens_ended ADD CONSTRAINT tokens_ended_id_check CHECK (id IN (1, 2));
INSERT INTO tokens_ended (id, number) VALUES (2, 1);
