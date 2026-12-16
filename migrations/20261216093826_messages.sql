-- Add migration script here
-- Short-term buffer for offline delivery. SQLocal on the client is the
-- source of truth; this table exists only so a device that missed a live
-- socket emit can catch up when it reconnects.
CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('direct', 'group')),
    sender_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    recipient_id UUID REFERENCES users(id) ON DELETE CASCADE,
    group_id UUID REFERENCES groups(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    image_url TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '30 days',
    CONSTRAINT message_target CHECK (
        (kind = 'direct' AND recipient_id IS NOT NULL AND group_id IS NULL)
        OR (kind = 'group' AND group_id IS NOT NULL AND recipient_id IS NULL)
    )
);

-- Fetch by recipient (direct) since a timestamp
CREATE INDEX messages_direct_inbox_idx
    ON messages (recipient_id, created_at ASC)
    WHERE kind = 'direct';

-- Fetch by group since a timestamp
CREATE INDEX messages_group_idx
    ON messages (group_id, created_at ASC)
    WHERE kind = 'group';

-- Purge job
CREATE INDEX messages_expires_at_idx ON messages (expires_at);