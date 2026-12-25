-- What is wrong with the server's machine now (trouble.rs), since when, and
-- when the owner's address was told last.
CREATE TABLE host_troubles (
    kind TEXT PRIMARY KEY,
    since TIMESTAMPTZ NOT NULL DEFAULT now(),
    told_at TIMESTAMPTZ
);
