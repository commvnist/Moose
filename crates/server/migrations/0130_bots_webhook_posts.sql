-- Posts to incoming webhooks, held in plaintext until a relayer encrypts
-- one into its channel (deleted in the same transaction) or for 24 hours.
CREATE TABLE webhook_posts (
    space bigint NOT NULL DEFAULT 0,
    id bigserial PRIMARY KEY,
    webhook bigint NOT NULL,
    channel bigint NOT NULL,
    content text NOT NULL,
    received_at bigint NOT NULL,
    claimed_by bytea,
    claimed_until bigint NOT NULL DEFAULT 0
);

CREATE INDEX webhook_posts_by_webhook ON webhook_posts (space, webhook, id);
CREATE INDEX webhook_posts_by_age ON webhook_posts (received_at);
