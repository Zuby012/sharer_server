-- Add migration script here
ALTER TABLE users ADD COLUMN banned_at TIMESTAMPTZ;
ALTER TABLE users ADD COLUMN banned_until TIMESTAMPTZ;  -- NULL = permanent
ALTER TABLE users ADD COLUMN ban_reason TEXT;