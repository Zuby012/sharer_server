-- Add migration script here
-- Follow graph. PK on (follower, followee) makes INSERT ... ON CONFLICT
-- idempotent in one statement; ON DELETE CASCADE cleans up if either user
-- is hard-deleted.
CREATE TABLE follows (
    follower_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    followee_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (follower_id, followee_id),
    CONSTRAINT follows_no_self CHECK (follower_id <> followee_id)
);

CREATE INDEX follows_followee_idx ON follows (followee_id);
CREATE INDEX follows_follower_idx ON follows (follower_id);

-- Profile fields the frontend's profile response expects but which the
-- schema did not have yet. Both nullable, no length limit enforced here
-- (validate at the future update-profile endpoint).
ALTER TABLE users ADD COLUMN bio TEXT;
ALTER TABLE users ADD COLUMN about TEXT;