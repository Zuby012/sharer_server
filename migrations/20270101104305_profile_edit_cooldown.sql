-- Add migration script here
-- Tracks when the profile was last successfully edited. NULL = never edited.
-- A user can edit once every 30 days after a successful edit.
ALTER TABLE users ADD COLUMN profile_edited_at TIMESTAMPTZ;