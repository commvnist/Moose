-- Each page that is read counts on its pass now, not each file alone. What the
-- database writes ahead of its tables, for a crash, would hold a line of every
-- one, and each would wait for the disk. A crash forgets only how much the
-- passes of this hour were used for.
ALTER TABLE read_passes SET UNLOGGED;
