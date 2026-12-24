-- On how many days the hub of a copy whose log is damaged gave no answer at
-- all: only it could mend the copy. `hub_silent_from` is the
-- `hub_unreachable_since` they count for, so that any answer, also one a
-- version before this column had, starts the count anew.
ALTER TABLE spaces ADD COLUMN hub_silent_days INTEGER;
ALTER TABLE spaces ADD COLUMN hub_silent_from TIMESTAMPTZ;
ALTER TABLE spaces ADD COLUMN hub_silent_on DATE;
