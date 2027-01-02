-- Run in a copy of the server's database before the copy takes its place. By
-- the numbers that PostgreSQL gave it, which the server keeps in the setting
-- `database_seen`, it notices a database that somebody put in place by hand,
-- and then starts much anew. A copy is none: it gets its own number there, if
-- what it was copied from, `moose`, had its own.
UPDATE server_settings
    SET value = convert_to(s.system_identifier || '/' || d.oid || '/' || 'server_settings'::regclass::oid, 'UTF8')
    FROM pg_control_system() s, pg_database d, pg_database was
    WHERE server_settings.name = 'database_seen'
        AND d.datname = current_database()
        AND was.datname = 'moose'
        AND convert_from(value, 'UTF8')
            = s.system_identifier || '/' || was.oid || '/' || 'server_settings'::regclass::oid;
