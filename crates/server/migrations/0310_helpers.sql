-- Friends who can give an account back (docs/adr/0014): what the home keeps
-- of them. It names nobody, and opens nothing. `drops_at`: a session alone
-- had it dropped, which every other one hears of and can undo until then.
CREATE TABLE helper_sets (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    set_id BYTEA NOT NULL CHECK (length(set_id) = 16),
    needed SMALLINT NOT NULL,
    boxes BYTEA NOT NULL,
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

-- New devices that ask for an account. `id` is made of a secret that the
-- device alone has. `first_yes`: when a friend first said that it is the
-- person, from which the account's devices have 7 days to stop it.
-- `given_at`: when the shares were first handed to the device.
CREATE TABLE helper_requests (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    id BYTEA NOT NULL CHECK (length(id) = 32),
    key BYTEA NOT NULL CHECK (length(key) = 32),
    -- Shows a friend who was told the code that the key is the device's.
    proof BYTEA NOT NULL CHECK (length(proof) = 32),
    -- The networks it came from, hashed with a secret of this server.
    site BYTEA NOT NULL,
    wide BYTEA NOT NULL,
    asked_at TIMESTAMPTZ NOT NULL,
    put_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    first_yes TIMESTAMPTZ,
    given_at TIMESTAMPTZ,
    ended BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (name, id)
);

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
