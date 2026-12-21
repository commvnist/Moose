-- One copy for a move at a time for each account, as before, but no longer
-- counting one that was answered for as complete and then given up unsettled
-- (`ready_at` set, `copied_at` cleared): its old hub can't be read, so
-- whether a move names it isn't known, and it is kept for months. The
-- account can move other conversations here meanwhile; how many such copies
-- it may have is bounded apart (moves.rs).
DROP INDEX spaces_one_copy;
CREATE UNIQUE INDEX spaces_one_copy ON spaces (creator)
    WHERE NOT landed AND NOT replica AND (copied_at IS NOT NULL OR ready_at IS NULL);
