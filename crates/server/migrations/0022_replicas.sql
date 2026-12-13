-- Copies of conversations hosted elsewhere, kept for this server's home
-- accounts among their members (replicas). A replica's row is a copy's
-- (migration 0020): `moved_from` and `moved_space` name the hub it
-- follows, `copier` the process following it. It is never `landed` while
-- it is a replica, so a server that doesn't know replicas never serves
-- one as its own, and gives it up as a copy no move followed; served
-- read-only once complete (`copied_at`).
ALTER TABLE spaces ADD COLUMN replica BOOLEAN NOT NULL DEFAULT false;
-- Every message the hub listed up to this id is held here: ids after it
-- are checked against the hub's list again, since messages needn't be
-- stored in id order.
ALTER TABLE spaces ADD COLUMN replica_checked BIGINT NOT NULL DEFAULT 0;
-- One copy for a move at a time for each account; its replicas don't
-- count, each bounded on its own.
DROP INDEX spaces_one_copy;
CREATE UNIQUE INDEX spaces_one_copy ON spaces (creator) WHERE NOT landed AND NOT replica;
