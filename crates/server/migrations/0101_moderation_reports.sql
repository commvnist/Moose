-- Reports of messages to a community's moderators.
--
-- Each device's report key, signed by the device: reporters seal a copy
-- of a report to it. Replaced when the device publishes it again.
CREATE TABLE report_keys (
    device BYTEA PRIMARY KEY CHECK (length(device) = 32),
    signed BYTEA NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- A report open in a space: which message it names, never who filed it.
-- Removed when a moderator closes it, when the message is deleted or
-- expires (the cascade), or 30 days after it was filed.
CREATE TABLE reports (
    space BIGINT NOT NULL,
    id BIGSERIAL NOT NULL,
    channel BIGINT NOT NULL,
    message BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (space, id),
    FOREIGN KEY (space, message) REFERENCES messages (space, id) ON DELETE CASCADE
);
CREATE INDEX reports_message ON reports (space, message);
CREATE INDEX reports_created ON reports (created_at);
-- The report sealed to each moderator device it was filed for.
CREATE TABLE report_copies (
    space BIGINT NOT NULL,
    report BIGINT NOT NULL,
    device BYTEA NOT NULL,
    sealed BYTEA NOT NULL,
    PRIMARY KEY (space, report, device),
    FOREIGN KEY (space, report) REFERENCES reports (space, id) ON DELETE CASCADE
);
CREATE INDEX report_copies_device ON report_copies (space, device);
