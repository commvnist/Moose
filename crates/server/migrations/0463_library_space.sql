-- What one library's files take is summed before each upload to a library.
CREATE INDEX blobs_counted ON blobs (space, channel) WHERE NOT removed AND NOT doomed;
