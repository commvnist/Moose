-- Devices are woken by tags (notify/tags.rs): what each left for the server
-- to find it by, without saying what any is for.
DROP TABLE push_wakes;
DROP TABLE push_tokens;

-- `session` is account_sessions.id, without a reference, which would cost a
-- look-up for each of some hundred rows a device leaves. Who ends a session
-- deletes its rows, and what is left over goes within a day (`tags::sweep`).
CREATE TABLE wake_tags (
    tag UUID NOT NULL,
    session BIGINT NOT NULL,
    needs SMALLINT NOT NULL,
    urgent BOOLEAN NOT NULL,
    period INT NOT NULL
);
CREATE UNIQUE INDEX wake_tags_tag ON wake_tags (tag, session) INCLUDE (needs, urgent);
CREATE INDEX wake_tags_session ON wake_tags (session);

-- The period at whose end a device was last asked to be opened, as its tags
-- end with it.
ALTER TABLE push_subscriptions ADD COLUMN reminded INT NOT NULL DEFAULT 0;

-- A push waits for a phone by the tag it was found by. Those from before name
-- what no phone knows now.
DELETE FROM push_waiting;
