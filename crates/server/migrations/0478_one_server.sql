-- This server stands alone: it keeps no copies of others' conversations, none
-- moves or is taken over, and it knows no other servers.
DROP TABLE failover_notices, founding_contact, founding_superseded, move_refusals, network_lists,
    peer_contact, peers, reach_reports, space_replicas, takeovers, doors;

-- Copies, and conversations that were still on their way here, go with all
-- that was stored of them. Their files lose their message and go with the next
-- sweep.
DO $$
DECLARE
    held TEXT;
BEGIN
    FOR held IN
        SELECT c.relname FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
        WHERE c.relkind = 'r' AND c.relnamespace = current_schema()::regnamespace
          AND a.attname = 'space' AND NOT a.attisdropped AND c.relname <> 'blobs'
    LOOP
        EXECUTE format('DELETE FROM %I WHERE space IN (SELECT id FROM spaces WHERE NOT landed OR replica)', held);
    END LOOP;
END
$$;
DELETE FROM spaces WHERE NOT landed OR replica;
-- Messages set aside.
DELETE FROM messages WHERE id < 0;
-- Of a deletion, only that it is one.
UPDATE messages SET deletes = '' WHERE deletes <> '';
DELETE FROM server_settings WHERE name = 'files_beside';

DROP INDEX messages_delete_tag;
ALTER TABLE messages DROP COLUMN aside_at, DROP COLUMN unlisted;
ALTER TABLE spaces
    DROP COLUMN landed, DROP COLUMN moved_from, DROP COLUMN moved_space, DROP COLUMN moved_root,
    DROP COLUMN moved_grant, DROP COLUMN copied_at, DROP COLUMN progress_at, DROP COLUMN copier,
    DROP COLUMN ready_at, DROP COLUMN replica, DROP COLUMN replica_checked,
    DROP COLUMN hub_unreachable_since, DROP COLUMN failed_over_through, DROP COLUMN superseded,
    DROP COLUMN superseded_at, DROP COLUMN lost_side, DROP COLUMN opened_by,
    DROP COLUMN hub_silent_days, DROP COLUMN hub_silent_from, DROP COLUMN hub_silent_on,
    DROP COLUMN hub_through, DROP COLUMN given_through;
