-- Each device in a call gives its key to the others by messages the server only
-- passes on: it keeps no group of a call and no key packages for one.
--
-- Their tables and columns stay, and so do the groups' last steps, for the
-- version before, which needs them where an update is taken back. What it
-- writes there meanwhile goes at the next start of this one (`migrate`).
DELETE FROM call_commits;
DELETE FROM key_packages WHERE call;
DELETE FROM claimed_key_packages WHERE call;
