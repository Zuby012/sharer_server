-- Add migration script here
-- Append-only log of profile changes. One row per PATCH that changes
-- at least one tracked field. Records both the pre-change (previous_*) and
-- post-change values for every tracked field — unchanged fields carry
-- identical current and previous values.
--
-- Tracked: username, nickname, first_name, last_name, date_of_birth, bio, about
-- Not tracked (per spec): email, phone, image
--
-- `previous_username` doubles as a permanent reservation: once a username
-- appears here, only the owning user_id can ever use it again (enforced in
-- `username_available`). This is why the index on previous_username is the
-- only history index needed for the check-username path.
CREATE TABLE user_profile_history (
    id BIGSERIAL PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    username TEXT NOT NULL,
    previous_username TEXT,
    nickname TEXT,
    previous_nickname TEXT,
    first_name TEXT,
    previous_first_name TEXT,
    last_name TEXT,
    previous_last_name TEXT,
    date_of_birth DATE,
    previous_date_of_birth DATE,
    bio TEXT,
    previous_bio TEXT,
    about TEXT,
    previous_about TEXT,
    changed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX user_profile_history_user_id_idx
    ON user_profile_history (user_id, changed_at DESC);

CREATE INDEX user_profile_history_prev_username_idx
    ON user_profile_history (previous_username)
    WHERE previous_username IS NOT NULL;