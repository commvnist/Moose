-- Friends who can give an account back (docs/adr/0014): what the home keeps
-- of them. It names nobody, and opens nothing. `drops_at`: a session alone
-- had it dropped, which every other one hears of and can undo until then.
CREATE TABLE helper_sets (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    set_id BYTEA NOT NULL CHECK (length(set_id) = 16),
    needed SMALLINT NOT NULL,
    boxes BYTEA NOT NULL,
    -- The account's keys that it was made with: with others it opens nothing.
    identity_key BYTEA NOT NULL,
    recovery_key BYTEA NOT NULL,
    -- The account's address then, to which what friends pass on is bound.
    address TEXT NOT NULL,
    -- Since when the account is suspended, as far as this took note of it:
    -- `drops_at`, here and of each friend, comes so much later.
    paused_at TIMESTAMPTZ,
    -- Requests made before this are over: from when it was chosen, somebody
    -- last signed in, stopped them or took a friend out.
    asks_from TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    drops_at TIMESTAMPTZ
);

CREATE TABLE helper_slots (
    name TEXT NOT NULL REFERENCES helper_sets ON DELETE CASCADE ON UPDATE CASCADE,
    slot SMALLINT NOT NULL,
    -- SHA-256 of the token by which the friend's app looks this up, and of
    -- the key that each answer takes.
    token_hash BYTEA NOT NULL,
    answer_hash BYTEA NOT NULL,
    -- Both sealed to the friend.
    answer BYTEA NOT NULL,
    share BYTEA NOT NULL,
    drops_at TIMESTAMPTZ,
    PRIMARY KEY (name, slot)
);
-- Helpers are found by what they alone have, before the account is looked at.
CREATE INDEX helper_slots_token ON helper_slots (token_hash);
CREATE INDEX helper_slots_answer ON helper_slots (answer_hash);

-- New devices that ask for an account. `id` is made of a secret that the
-- device alone has. `state` changes in `helpers::step` alone, which has the
-- steps there are; a request belongs to one set. `waits_from`: when a friend
-- first said that it is the person, from which the account's devices have 7
-- days to stop it.
CREATE TABLE helper_requests (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    id BYTEA NOT NULL CHECK (length(id) = 32),
    set_id BYTEA NOT NULL,
    state TEXT NOT NULL DEFAULT 'asked' CHECK (state IN ('asked', 'waiting', 'given', 'ended')),
    key BYTEA NOT NULL CHECK (length(key) = 32),
    -- The networks it came from, hashed with a secret of this server.
    site BYTEA NOT NULL,
    wide BYTEA NOT NULL,
    asked_at TIMESTAMPTZ NOT NULL,
    put_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    waits_from TIMESTAMPTZ,
    -- The friends who passed on their share for it, also where they took
    -- their yes back since: each does so once.
    passed_by SMALLINT[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (name, id),
    CHECK ((state = 'asked') = (waits_from IS NULL))
);
-- What a device is told of. One nobody said yes to isn't in it, as if it had
-- never been kept.
CREATE INDEX helper_requests_told ON helper_requests (id) WHERE state <> 'asked';

CREATE TABLE helper_answers (
    name TEXT NOT NULL,
    slot SMALLINT NOT NULL,
    request BYTEA NOT NULL,
    -- The friend's share and whose account it is, sealed to the request's
    -- key.
    passed BYTEA,
    -- One yes at a time.
    PRIMARY KEY (name, slot),
    FOREIGN KEY (name, slot) REFERENCES helper_slots ON DELETE CASCADE ON UPDATE CASCADE,
    FOREIGN KEY (name, request) REFERENCES helper_requests ON DELETE CASCADE ON UPDATE CASCADE
);

-- Whose shares a device was given, for the account's own devices, until the
-- recovery key is replaced: the slots of that set, which may be gone.
CREATE TABLE helper_given (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    request BYTEA NOT NULL,
    set_id BYTEA NOT NULL,
    slots SMALLINT[] NOT NULL,
    -- What the device can have made of them.
    recovery_key BYTEA NOT NULL,
    PRIMARY KEY (name, request)
);
