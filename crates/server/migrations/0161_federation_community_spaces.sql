-- A copy of a community another server hosts, kept here for that
-- server's network (ReplicaSet), is a numbered space of kind community
-- (SpaceKind 0), as a copy of a conversation is one of its own kind.
-- Space 0 stays this server's own community, which has no row here.
ALTER TABLE spaces DROP CONSTRAINT spaces_kind_check;
ALTER TABLE spaces ADD CONSTRAINT spaces_kind_check CHECK (kind IN (0, 1, 2));
