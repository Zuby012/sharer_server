-- Add migration script here
-- Status tracking for direct messages.
-- Written for EVERY direct message, regardless of whether the body was
-- stored in `messages`. Group messages are not tracked here; they stay
-- at 'sent' on the client side.
CREATE TABLE message_status (
    id           TEXT PRIMARY KEY,
    sender_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    recipient_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    status       TEXT NOT NULL DEFAULT 'sent'
                 CHECK (status IN ('sent', 'delivered', 'viewed')),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL DEFAULT now() + interval '30 days',
    CONSTRAINT status_sender_recipient_distinct CHECK (sender_id <> recipient_id)
);

CREATE INDEX message_status_sender_updated_idx
    ON message_status (sender_id, updated_at);

CREATE INDEX message_status_expires_at_idx
    ON message_status (expires_at);

CREATE TRIGGER message_status_updated_at BEFORE UPDATE ON message_status
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();