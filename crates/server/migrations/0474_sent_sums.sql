-- What each account sent lately (src/media/sent.rs), under a keyed mark of
-- it. A row is the sum of one period (goes 0) or of what goes by itself at
-- one time (period 0).
CREATE TABLE sent_sums (
    mark BYTEA NOT NULL,
    period BIGINT NOT NULL,
    goes BIGINT NOT NULL,
    megabytes BIGINT NOT NULL CHECK (megabytes > 0),
    PRIMARY KEY (mark, period, goes)
) WITH (fillfactor = 50);
