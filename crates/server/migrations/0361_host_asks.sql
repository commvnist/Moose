-- When the owner last asked the machine for a backup or an update (asks.rs).
CREATE TABLE host_asks (
    wish TEXT PRIMARY KEY,
    asked_at TIMESTAMPTZ NOT NULL
);
