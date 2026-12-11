-- Records when a refresh token was last rotated, so a replay of the old token
-- within a short grace window (two tabs refreshing at once) is not treated
-- as theft.
ALTER TABLE sessions ADD COLUMN rotated_at TIMESTAMPTZ;
