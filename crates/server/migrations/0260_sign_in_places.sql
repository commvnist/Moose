-- Where each account signed in from lately, so that others' wrong passwords
-- can't keep its owner out there. `place` is a hash of the name and the
-- network, keyed with a secret of this server: never the address itself.
CREATE TABLE sign_in_places (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    place BYTEA NOT NULL CHECK (length(place) = 32),
    last_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (name, place)
);
