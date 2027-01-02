-- The number in every sending token, which the server raises where somebody
-- lost the right to send and the log doesn't say so: every token from before
-- is void at once. Which are theirs can't be told, so all are.
CREATE TABLE tokens_ended (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    number BIGINT NOT NULL,
    -- When it rose lately, and when for what members did themselves.
    raised_at TIMESTAMPTZ[] NOT NULL DEFAULT '{}',
    raised_by_members_at TIMESTAMPTZ[] NOT NULL DEFAULT '{}',
    -- Since when it is to rise, where it rose as often as it may.
    owed_since TIMESTAMPTZ,
    -- Whether only for what members did themselves, which waits for their
    -- share of the rises.
    owed_by_members BOOLEAN NOT NULL DEFAULT false
);
INSERT INTO tokens_ended (id, number) VALUES (1, 1);
