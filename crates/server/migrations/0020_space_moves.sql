-- Conversations moved here from another server. A space being copied in
-- is not served (`landed` false) until the move naming this server lands
-- in its log; spaces made here are landed from the start.
ALTER TABLE spaces ADD COLUMN landed BOOLEAN NOT NULL DEFAULT true;
-- Where it came from: its hub then, and its id there.
ALTER TABLE spaces ADD COLUMN moved_from TEXT;
ALTER TABLE spaces ADD COLUMN moved_space BIGINT;
-- The founding entry's hash the mover named, which the copy must have.
ALTER TABLE spaces ADD COLUMN moved_root BYTEA;
-- When the copy last caught up with its hub (null while copying), and
-- when its copier last made progress: a copier silent for 90 seconds has
-- stopped, and the next to ask takes over.
ALTER TABLE spaces ADD COLUMN copied_at TIMESTAMPTZ;
ALTER TABLE spaces ADD COLUMN progress_at TIMESTAMPTZ;
-- The copier holding the copy, by a token it drew when it took it: one
-- whose copy another took over writes nothing more to it.
ALTER TABLE spaces ADD COLUMN copier BYTEA;
-- When this server last told the old hub that the copy is complete: a
-- move may name the copy from then on, so it is dropped only once the old
-- hub's log, read since, doesn't.
ALTER TABLE spaces ADD COLUMN ready_at TIMESTAMPTZ;
CREATE UNIQUE INDEX spaces_moved ON spaces (moved_from, moved_space) WHERE moved_from IS NOT NULL;
-- One copy not yet landed at a time for each account, a copy kept while
-- its old hub can't be read included: each may hold files up to a tenth
-- of the media cap, so the account waits until it lands or is dropped
-- (within a week of its last answer) before another is copied for it.
CREATE UNIQUE INDEX spaces_one_copy ON spaces (creator) WHERE NOT landed;
-- Why a copy was refused for being past this server's bounds, kept an
-- hour so that asking again tells the member rather than copying it again.
CREATE TABLE move_refusals (
    moved_from TEXT NOT NULL,
    moved_space BIGINT NOT NULL,
    reason TEXT NOT NULL,
    refused_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (moved_from, moved_space)
);
