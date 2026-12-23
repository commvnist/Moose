-- Messages and files of direct and group conversations are stored without
-- who sent them. Those stored before, or by an earlier version since, are
-- cleared of it in batches while the server runs (`senders::forget`), at
-- each start. `vacuum_due`: some were, and the tables haven't been vacuumed
-- after, which is when PostgreSQL lets go of the old rows.
CREATE TABLE senders_forgotten (
    only_row BOOLEAN PRIMARY KEY DEFAULT true CHECK (only_row),
    vacuum_due BOOLEAN NOT NULL DEFAULT false
);
INSERT INTO senders_forgotten DEFAULT VALUES;
