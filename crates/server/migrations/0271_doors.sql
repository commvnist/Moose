-- The servers this one deals with, and their doors: the secret path a
-- private server is reached by. `door`: theirs, once a request of theirs
-- gave it and their card was read through it. `told`: the SHA-256 of this
-- server's door they answered to last; `old`: that answer was of a version
-- that knows no doors. `next_at`: when to say hello again, Unix seconds,
-- after `tries` that got no answer.
CREATE TABLE doors (
    domain TEXT PRIMARY KEY,
    door TEXT,
    told BYTEA,
    old BOOLEAN NOT NULL DEFAULT false,
    tries INT NOT NULL DEFAULT 0,
    next_at BIGINT NOT NULL DEFAULT 0
);
-- The SHA-256 of the door that last let someone in: a signed-in device, as
-- its app said; a member's app, as they connected; a webhook's service.
ALTER TABLE account_sessions ADD COLUMN door_known BYTEA;
ALTER TABLE identities ADD COLUMN door_known BYTEA;
CREATE TABLE webhook_doors (
    webhook BIGINT PRIMARY KEY,
    door_known BYTEA NOT NULL
);
