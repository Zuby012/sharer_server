-- Add migration script here
ALTER TABLE sessions ADD COLUMN previous_token_hash TEXT;
CREATE INDEX sessions_previous_token_hash_idx
    ON sessions (previous_token_hash) WHERE previous_token_hash IS NOT NULL;