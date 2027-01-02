-- The passes that files of the community are read with (media/passes.rs), and
-- how many bytes each was used for. A pass is known by the hash of what its
-- holder showed, which nothing ties to who was given it. Rows go once their
-- hour and the next are over.
CREATE TABLE read_passes (
    hash BYTEA PRIMARY KEY,
    period BIGINT NOT NULL,
    used BIGINT NOT NULL
) WITH (fillfactor = 70);
CREATE INDEX read_passes_period ON read_passes (period);
