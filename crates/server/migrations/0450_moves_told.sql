-- The server a conversation left by an ordinary move took that move itself, but
-- put back to a backup from before, it serves the conversation as if it were
-- still there. So it is told for a week, again and again, however it answers.
ALTER TABLE failover_notices ADD COLUMN by_move BOOLEAN NOT NULL DEFAULT false;
