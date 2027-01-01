-- The channels and threads a device chose beside its wake's level, as the
-- encoded SetWake with those two lists alone; empty: none.
ALTER TABLE push_wakes ADD COLUMN places BYTEA NOT NULL DEFAULT '';
