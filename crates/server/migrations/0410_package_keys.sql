-- The server keeps no package of one device that has another's last-resort
-- keys (delivery.rs). Those stored before that was seen to go. They stand
-- where moose_core::encryption::PACKAGE_KEYS_AT says. Of two last-resort
-- packages nothing says which came first, so both go: the app of a device that
-- has none publishes a new set as soon as it connects.
--
-- Read twice, since kept in between they would take room on a full disk; only
-- the few of last resort are held in memory.
DELETE FROM key_packages WHERE id IN (
    WITH keys AS NOT MATERIALIZED (
        SELECT id, space, device_key, last_resort, sha256(key) AS key
        FROM key_packages, unnest(ARRAY[
            substring(package from 11 for 1216), substring(package from 1229 for 1216)]) AS key
        WHERE length(key) = 1216
    )
    SELECT a.id FROM keys a JOIN keys b ON b.space = a.space AND b.key = a.key
    WHERE b.last_resort AND a.device_key <> b.device_key
);
