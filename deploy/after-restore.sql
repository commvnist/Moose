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
BEGIN
    -- Past every message written since the backup, and no further: a
    -- conversation can move to another server only while its ids are at
    -- most 2^32 ahead of that server's, so this leaves room for about 250
    -- restores. Where `moose restore` replaces a database in use, it names
    -- that one's last number, which is past the backup's when a backup is put
    -- back twice, or a restore is taken back.
    IF to_regclass('messages_id_seq') IS NOT NULL THEN
        PERFORM setval('messages_id_seq', greatest(
            nextval('messages_id_seq'),
            nullif(current_setting('comvoip.numbered', true), '')::bigint) + (1 << 24));
    END IF;

    -- One-time keys, of which the devices have thrown the used ones away.
    -- Each device brings new ones when it connects, and can be reached by
    -- its last-resort one until then.
    IF to_regclass('key_packages') IS NOT NULL THEN
        DELETE FROM key_packages WHERE NOT last_resort;
    END IF;

    -- What was under way: changes someone had claimed, webhook posts that
    -- were delivered since, and sign-ins and device links.
    FOREACH once IN ARRAY ARRAY['commit_leases', 'webhook_posts', 'ceremonies', 'link_relays'] LOOP
        IF to_regclass(once) IS NOT NULL THEN
            EXECUTE format('DELETE FROM %I', once);
        END IF;
    END LOOP;

    -- That the database was restored: when, from a backup of when (where
    -- `moose restore` says so), and that the steps of the encryption
    -- groups (groups.epoch, call_groups.epoch) haven't been moved on yet.
    -- This must not move them: apps that can't tell that the server lost
    -- their group would stop sending. A server whose apps can moves them
    -- when it finds this, and says so here. Older ones don't read it.
    INSERT INTO server_settings (name, value)
        SELECT 'restored', convert_to(json_build_object(
            'at', floor(extract(epoch FROM now())),
            'backup', nullif(current_setting('comvoip.backup_made', true), '')::bigint,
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
