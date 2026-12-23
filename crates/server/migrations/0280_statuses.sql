-- What members say of themselves in a space, sealed by their device, and
-- whether they appear offline there. `tag` is random and new each time one
-- is stored. No time and no count is kept: equal ones in two spaces would
-- point to one person. `joined` is the sequence of the log's entry they
-- joined by, so that one of an earlier membership is told apart.
CREATE TABLE member_statuses (
    space BIGINT NOT NULL,
    member BYTEA NOT NULL,
    joined BIGINT NOT NULL,
    hidden BOOLEAN NOT NULL DEFAULT false,
    sealed BYTEA,
    tag BYTEA,
    PRIMARY KEY (space, member)
);
-- Until when the account's devices get no pushes but those about its
-- safety; 'infinity': until the person ends it.
ALTER TABLE home_accounts ADD COLUMN quiet_until TIMESTAMPTZ;
