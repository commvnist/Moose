-- Reachability reports members left at a replica kept here while their
-- devices read it because its hub was out of reach (LeaveReport): the
-- server a failover goes to gathers them from each server the log names,
-- so the failover carries the reports of most members. One per member and
-- replica, the newest; each kept an hour.
CREATE TABLE reach_reports (
    space BIGINT NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    member BYTEA NOT NULL,
    report BYTEA NOT NULL,
    made_at BIGINT NOT NULL,
    until TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (space, member)
);
CREATE INDEX reach_reports_until ON reach_reports (until);
