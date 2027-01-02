-- What members have used of their limits. A row says only when the limit is
-- whole again, an hour or a day from now at most, and goes once it is: no
-- record of what was sent, or when. Counted where what it pays for is
-- stored, so that a restart gives nobody anything again.
CREATE TABLE allowances (
    -- A hash of the member's key under a key that isn't in the database
    -- (allowances.rs, `mark`).
    member BYTEA NOT NULL,
    -- -1 for a limit over every space together.
    space BIGINT NOT NULL,
    what SMALLINT NOT NULL,
    full_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (member, space, what)
) WITH (fillfactor = 50);

-- The sending tokens each member got free in an hour (sealed.rs): three
-- numbers for each channel and kind, one after the other: the channel, the
-- kind and how many. `member` as above.
CREATE TABLE free_tokens (
    member BYTEA NOT NULL,
    space BIGINT NOT NULL,
    period BIGINT NOT NULL,
    given BIGINT[] NOT NULL,
    PRIMARY KEY (member, space)
) WITH (fillfactor = 50);
