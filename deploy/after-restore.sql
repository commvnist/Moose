-- Run once on a database put back from a backup, before the server uses it.
--
-- The apps remember things the backup is older than. Without this the
-- server would number new messages with ids the apps have already seen, and
-- nobody would see them; and it would hand out things that work only once
-- and have been used since.
--
-- Plain SQL, since `moose restore` also runs it for a server older than
-- this file. Whatever such a server's database lacks is skipped. All of it
-- happens, or none.
BEGIN;

DO $$
DECLARE
    once TEXT;
    -- More than twice what a server that takes a conversation over leaves
    -- free (`FAILOVER_GAP` in moves.rs, up to 2^25).
    further CONSTANT BIGINT := 1 << 26;
    -- Whether the database is known to lack what was written after the
    -- backup: `moose restore` and `moose restored yes` say so. A server
    -- that only finds its database in a new place can't know: moving it to
    -- another machine looks the same. A mark not yet acted on still holds.
    went_back CONSTANT BOOLEAN := coalesce(current_setting('moose.went_back', true), '') = 'yes'
        OR coalesce((SELECT convert_from(value, 'UTF8')::json->>'went_back' = 'true'
                        AND convert_from(value, 'UTF8')::json->>'steps_moved' = 'false'
                     FROM server_settings WHERE name = 'restored'), false);
BEGIN
    -- Past every message written since the backup, also where this server took
    -- a conversation over meanwhile, and no further: a conversation can move
    -- to another server only while its ids are at most 2^32 ahead of that
    -- server's, so this leaves room for about 60 restores. Where
    -- `moose restore` replaces a database in use, it names that one's last
    -- number, which is past the backup's when a backup is put back twice, or a
    -- restore is taken back.
    IF to_regclass('messages_id_seq') IS NOT NULL THEN
        PERFORM setval('messages_id_seq', greatest(
            nextval('messages_id_seq'),
            nullif(current_setting('moose.numbered', true), '')::bigint) + further);
    END IF;

    -- The same for each conversation, for whoever goes on from here: where it
    -- lives here, the place of a deleted message, in no channel, says how far
    -- numbers were given. A copy may be taken over here again, with the same
    -- numbers left free as before the restore.
    IF to_regclass('takeovers') IS NOT NULL THEN
        INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
            SELECT s.id, (SELECT last_value FROM messages_id_seq), 0, '', 0, '', 0, sha256('')
            FROM (SELECT id FROM spaces WHERE landed
                  UNION SELECT 0 WHERE EXISTS (SELECT 1 FROM governance_log WHERE space = 0)) s
            ON CONFLICT DO NOTHING;
        UPDATE spaces SET given_through = greatest(given_through,
                greatest(replica_checked, (SELECT max(id) FROM messages WHERE space = spaces.id)) + further)
            WHERE NOT landed;
    END IF;

    -- One-time keys, of which the devices have thrown the used ones away.
    -- Each device brings new ones when it connects, and can be reached by
    -- its last-resort one until then.
    IF to_regclass('key_packages') IS NOT NULL THEN
        DELETE FROM key_packages WHERE NOT last_resort;
    END IF;

    -- What was under way: changes someone had claimed, sign-ins and device
    -- links, and webhook posts that were delivered since. Where nothing is
    -- known to be missing, those posts are still to be delivered.
    FOREACH once IN ARRAY ARRAY['commit_leases', 'webhook_posts', 'ceremonies', 'link_relays'] LOOP
        IF to_regclass(once) IS NOT NULL AND (went_back OR once <> 'webhook_posts') THEN
            EXECUTE format('DELETE FROM %I', once);
        END IF;
    END LOOP;

    -- That the database was restored: when, from a backup of when (where
    -- `moose restore` says so), and that the steps of the encryption
    -- groups (groups.epoch, call_groups.epoch) haven't been moved on yet.
    -- This must not move them: the apps of a server older than 0.7.0 can't
    -- tell that it lost their group, and would stop sending. 0.7.0 and later
    -- move them at their next start (db.rs, `MOVE_STEPS`) and say so here,
    -- but only where the database went back: each device then has to get into
    -- each group again. Otherwise `moose doctor` asks.
    INSERT INTO server_settings (name, value)
        SELECT 'restored', convert_to(json_build_object(
            'at', floor(extract(epoch FROM now())),
            'backup', nullif(current_setting('moose.backup_made', true), '')::bigint,
            'went_back', went_back,
            'steps_moved', false)::text, 'UTF8')
        ON CONFLICT (name) DO UPDATE SET value = excluded.value;

    -- The numbers PostgreSQL gave this installation, this database and this
    -- table, by which a server notices that it was restored by other means
    -- (db.rs, `after_restore`).
    INSERT INTO server_settings (name, value)
        SELECT 'database_seen',
               convert_to(s.system_identifier || '/' || d.oid || '/' || 'server_settings'::regclass::oid, 'UTF8')
        FROM pg_database d, pg_control_system() s
        WHERE d.datname = current_database()
        ON CONFLICT (name) DO UPDATE SET value = excluded.value;
END
$$;

COMMIT;
