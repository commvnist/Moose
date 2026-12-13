-- Home inboxes: friend requests, their answers and invitations to
-- conversations, each signed by its sender.
CREATE TABLE inbox_items (
    id BIGSERIAL PRIMARY KEY,
    recipient TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    sender BYTEA NOT NULL CHECK (length(sender) = 32),
    item_id BYTEA NOT NULL CHECK (length(item_id) = 16),
    -- The signed item; emptied once the recipient deletes it.
    item BYTEA,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted BOOLEAN NOT NULL DEFAULT false,
    -- Kept 30 days after deletion too, so a retry is not stored twice.
    UNIQUE (recipient, sender, item_id),
    CHECK (deleted OR item IS NOT NULL)
);
CREATE INDEX inbox_items_waiting ON inbox_items (recipient, id) WHERE NOT deleted;
CREATE INDEX inbox_items_received ON inbox_items (received_at);

-- Identities a home user befriended (until NULL) or asked (until the
-- request lapses), which alone may send that user accepts and invites.
CREATE TABLE inbox_contacts (
    name TEXT NOT NULL REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    identity BYTEA NOT NULL CHECK (length(identity) = 32),
    until TIMESTAMPTZ,
    PRIMARY KEY (name, identity)
);
CREATE INDEX inbox_contacts_until ON inbox_contacts (until) WHERE until IS NOT NULL;

CREATE TABLE account_settings (
    name TEXT PRIMARY KEY REFERENCES home_accounts ON DELETE CASCADE ON UPDATE CASCADE,
    friend_requests TEXT NOT NULL DEFAULT 'everyone' CHECK (friend_requests IN ('everyone', 'nobody')),
    dms_at_home BOOLEAN NOT NULL DEFAULT false
);
