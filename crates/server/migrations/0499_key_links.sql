-- For each channel, the key it had at one step of its group, sealed under the
-- one it had at a later step (delivery/links.rs): a new device goes back along
-- these, and asks nobody. At most four stand for each step, one from each
-- account, and two more from who may manage the channel (kept_place), which are
-- tried first. Who made one is a mark whose key is in the server's memory alone.
CREATE TABLE key_links (
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    to_epoch BIGINT NOT NULL,
    from_epoch BIGINT NOT NULL CHECK (from_epoch >= 0 AND from_epoch < to_epoch),
    giver BYTEA NOT NULL CHECK (length(giver) = 16),
    sealed BYTEA NOT NULL CHECK (length(sealed) = 72),
    kept_place BOOLEAN NOT NULL,
    PRIMARY KEY (space, channel, to_epoch, giver)
);

-- The channel's last epoch in a run, once that is over or the server counts on
-- from further up (db.rs, `MOVE_STEPS`): links are of steps that were alone.
ALTER TABLE group_segments ADD COLUMN last_epoch BIGINT;

-- Nobody is asked for keys any more, so nobody has to say who answers.
DROP TABLE keyring_answers;
