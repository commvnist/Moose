-- An inbox holds what strangers ask, sealed. Who asks stands inside alone, and
-- nobody's friends are listed here any more, nor whom somebody asked.
DROP TABLE inbox_items;
DROP TABLE inbox_contacts;
DROP TABLE account_settings;
CREATE TABLE inbox_items (
    -- Of who sent it and for whom: one from a sender in 30 days. Whoever has the
    -- database alone can't tell whose it is.
    mark BYTEA PRIMARY KEY,
    recipient TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    -- Random, by the sender's app: what is sent twice is stored once.
    id BYTEA NOT NULL,
    -- Sealed to the recipient, always of one size. Empty once they dealt with it.
    sealed BYTEA CHECK (length(sealed) = 1096),
    received_on DATE NOT NULL DEFAULT (now() AT TIME ZONE 'UTC')::date
);
CREATE INDEX inbox_items_recipient ON inbox_items (recipient);
CREATE INDEX inbox_items_received ON inbox_items (received_on);
ALTER TABLE home_accounts ADD COLUMN inbox_open BOOLEAN NOT NULL DEFAULT true;
