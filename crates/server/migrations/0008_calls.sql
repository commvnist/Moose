-- Who is in each call, as LiveKit last listed it. LiveKit is the record;
-- this keeps its last answer per room so connecting members read it
-- without asking LiveKit. Rows go when a room empties or LiveKit no longer
-- lists it.
CREATE TABLE call_rooms (
    room TEXT PRIMARY KEY,
    space BIGINT NOT NULL,
    channel BIGINT NOT NULL,
    participants JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX call_rooms_space ON call_rooms (space);
