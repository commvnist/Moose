-- Of a channel too large to bound every change (delivery.rs): when a member's
-- allowance of changes others couldn't read is full again, and that of groups
-- started in another's place. Null where it is.
ALTER TABLE commit_pace
    ADD COLUMN faults_full_at TIMESTAMPTZ,
    ADD COLUMN complaints_full_at TIMESTAMPTZ;
-- Whether somebody said they couldn't read that change: it counts once. And who
-- asked to be added anew for it, until they start a group for that.
ALTER TABLE commit_senders
    ADD COLUMN complained_of BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN start_by BYTEA;
-- Whether holding it is the start of such a group; and whether that was counted
-- as a complaint, which then is for the change it is started for.
ALTER TABLE commit_leases
    ADD COLUMN counted BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN complains BOOLEAN NOT NULL DEFAULT false;
