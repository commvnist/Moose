-- Every call is held on this server's own LiveKit, and nobody's requests come
-- through another server.
DROP TABLE relay_nonces;
DROP TABLE ticket_nonces;
DROP TABLE call_presence;
DROP TABLE call_servers;
ALTER TABLE call_rooms DROP COLUMN via;
