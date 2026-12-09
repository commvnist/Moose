-- A channel's group can be replaced by a new one (after a commit every
-- device refuses). Channel epochs count on across groups; this is the
-- channel epoch the current group started at, which its MLS group id
-- names.
ALTER TABLE groups ADD COLUMN start_epoch BIGINT NOT NULL DEFAULT 0 CHECK (start_epoch >= 0);
