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
    -- When the backup was made, in Unix seconds, or null: as `moose restore`
    -- says, else as its newest message does.
    newest BIGINT := nullif(current_setting('moose.backup_made', true), '')::bigint;
    since DOUBLE PRECISION;
    further BIGINT;
    -- The last message that the backup holds.
    held BIGINT;
    -- Whether each conversation notes here how far numbers went: where a
    -- deleted message leaves its place.
    noted CONSTANT BOOLEAN := to_regclass('spaces') IS NOT NULL AND EXISTS (
        SELECT FROM pg_attribute WHERE attrelid = to_regclass('messages') AND attname = 'deleted_hash' AND NOT attisdropped);
    -- Whether the database is known to lack what was written after the
    -- backup: `moose restore` and `moose restored yes` say so. A server
    -- that only finds its database in a new place can't know: moving it to
    -- another machine looks the same. A mark not yet acted on still holds.
    went_back CONSTANT BOOLEAN := coalesce(current_setting('moose.went_back', true), '') = 'yes'
        OR coalesce((SELECT convert_from(value, 'UTF8')::json->>'went_back' = 'true'
                        AND convert_from(value, 'UTF8')::json->>'steps_moved' = 'false'
                     FROM server_settings WHERE name = 'restored'), false);
BEGIN
    -- Past every message written since the backup, by 2^26 at least. Past what
    -- it gave after an earlier restore of the same backup too: so it goes
    -- further the longer ago the backup is, by 1024 for each second of the
    -- first 24 days and 64 for each after, more than any server takes. Where `moose restore`
    -- replaces a database in use, it names that one's last number as well.
    -- A message dated later than now says nothing of when the backup was made.
    -- Of two restores of one backup the second must go further than the first,
    -- or apps that read on from the highest number they know miss what is
    -- written then. That holds wherever the clock is right the second time.
    -- Where it is behind the backup, or nothing says when that was made, how
    -- far goes by chance, short of what a right clock gives: two such restores
    -- most likely stay apart, but the second may go less far. So `moose restore`
    -- refuses to run with such a clock.
    IF newest IS NULL AND to_regclass('messages') IS NOT NULL THEN
        EXECUTE 'SELECT max(server_time) FROM messages WHERE server_time <= extract(epoch FROM now())' INTO newest;
    END IF;
    since := greatest(0, coalesce(extract(epoch FROM now()) - newest, 0));
    further := (1 << 26)
        + CASE WHEN since > 0 THEN 1 << 26 ELSE floor(random() * (1 << 26)) END
        + floor(least(since, 1 << 21) * 1024 + least(greatest(since - (1 << 21), 0), 1 << 28) * 64);
    IF to_regclass('messages_id_seq') IS NOT NULL THEN
        SELECT coalesce(max(id), 0) INTO held FROM messages;
        PERFORM setval('messages_id_seq', greatest(
            nextval('messages_id_seq'),
            nullif(current_setting('moose.numbered', true), '')::bigint) + further);
        -- The apps are told which numbers were given to messages that the
        -- database lacks, `[[after, through]]` for each restore: to who has
        -- one it says that it is no longer on the server.
        INSERT INTO server_settings (name, value)
            SELECT 'numbers_lost', convert_to(jsonb_build_array(jsonb_build_array(held, last_value))::text, 'UTF8')
            FROM messages_id_seq
            ON CONFLICT (name) DO UPDATE SET value = convert_to(
                (convert_from(server_settings.value, 'UTF8')::jsonb || convert_from(excluded.value, 'UTF8')::jsonb)::text, 'UTF8');
    END IF;

    -- The same for each conversation: the place of a deleted message, in no
    -- channel, says how far numbers were given. Here, not at the server's
    -- start: after `moose rollback --with-data` one starts that doesn't do it.
    IF noted THEN
        INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
            SELECT s.id, (SELECT last_value FROM messages_id_seq), 0, '', 0, '', 0, sha256('')
            FROM (SELECT id FROM spaces
                  UNION SELECT 0 WHERE EXISTS (SELECT 1 FROM governance_log WHERE space = 0)) s
            ON CONFLICT DO NOTHING;
    END IF;

    -- One-time keys, of which the devices have thrown the used ones away.
    -- Each device brings new ones when it connects, and can be reached by
    -- its last-resort one until then.
    IF to_regclass('key_packages') IS NOT NULL THEN
        DELETE FROM key_packages WHERE NOT last_resort;
    END IF;

    -- The number that ends the tokens messages are paid with: those spent
    -- since the backup would pay again. Past every number given since, which
    -- rises six times an hour at most, so that apps don't meet one again.
    IF to_regclass('tokens_ended') IS NOT NULL THEN
        EXECUTE 'UPDATE tokens_ended SET number = number + 7 + 6 * ceil($1 / 3600)::bigint,
                     raised_at = ''{}'', raised_by_members_at = ''{}'', owed_since = NULL' USING since;
    END IF;

    -- What was under way: changes someone had claimed, sign-ins and device
    -- links.
    FOREACH once IN ARRAY ARRAY['commit_leases', 'ceremonies', 'link_relays'] LOOP
        IF to_regclass(once) IS NOT NULL THEN
            EXECUTE format('DELETE FROM %I', once);
        END IF;
    END LOOP;

    -- That the database was restored: when, from a backup of when (where
    -- `moose restore` says so), and that the steps of the encryption
    -- groups (groups.epoch) haven't been moved on yet.
    -- This must not move them: the apps of a server older than 0.7.0 can't
    -- tell that it lost their group, and would stop sending. 0.7.0 and later
    -- move them at their next start (db.rs, `MOVE_STEPS`) and say so here,
    -- but only where the database went back: each device then has to get into
    -- each group again. Otherwise `moose doctor` asks. How far
    -- numbers went is noted then too (db.rs, `NOTE_NUMBERS`) where the
    -- database lacks the column for that until the server has started.
    INSERT INTO server_settings (name, value)
        SELECT 'restored', convert_to(json_build_object(
            'at', floor(extract(epoch FROM now())),
            'backup', nullif(current_setting('moose.backup_made', true), '')::bigint,
            'went_back', went_back,
            'steps_moved', false,
            'numbers_noted', noted)::text, 'UTF8')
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
