-- Sharer: full auth schema
-- Tables: users, accounts, sessions, verifications

-- Keeps updated_at current on every UPDATE
CREATE OR REPLACE FUNCTION set_updated_at() RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = now();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

-- ============================================================
-- users: one row per person
-- ============================================================
CREATE TABLE users (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    username TEXT NOT NULL,
    nickname TEXT,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    email TEXT,
    phone TEXT,
    email_verified BOOLEAN NOT NULL DEFAULT FALSE,
    phone_verified BOOLEAN NOT NULL DEFAULT FALSE,
    date_of_birth DATE,
    image TEXT,
    deleted_at TIMESTAMPTZ,                 -- soft delete marker (NULL = active)
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT username_lowercase CHECK (username = lower(username)),
    CONSTRAINT email_lowercase CHECK (email = lower(email)),
    CONSTRAINT phone_or_email_required CHECK (phone IS NOT NULL OR email IS NOT NULL)
);

-- Uniqueness only applies to active users, so a deleted user's
-- username, email and phone can be reused.
-- Names match the default constraint names the register handler checks.
CREATE UNIQUE INDEX users_username_key ON users (username) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX users_email_key ON users (email) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX users_phone_key ON users (phone) WHERE deleted_at IS NULL;

-- Speeds up the purge job that hard-deletes old soft-deleted users
CREATE INDEX users_deleted_at_idx ON users (deleted_at) WHERE deleted_at IS NOT NULL;

-- ============================================================
-- accounts: one row per way a user can sign in
-- ('credential' = username/email/phone + password, or an OAuth provider)
-- ============================================================
CREATE TABLE accounts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider_id TEXT NOT NULL,              -- 'credential', 'google', 'apple', ...
    account_id TEXT NOT NULL,               -- provider's user ID (credential: the user's own id)
    password_hash TEXT,                     -- Argon2 hash, only for 'credential'
    access_token TEXT,                      -- OAuth tokens: encrypt before saving
    refresh_token TEXT,
    id_token TEXT,
    access_token_expires_at TIMESTAMPTZ,
    refresh_token_expires_at TIMESTAMPTZ,
    scope TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (provider_id, account_id),
    UNIQUE (user_id, provider_id),
    CONSTRAINT credential_needs_password
        CHECK (provider_id <> 'credential' OR password_hash IS NOT NULL)
);

-- ============================================================
-- sessions: one row per logged-in device
-- ============================================================
CREATE TABLE sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,        -- SHA-256 of the refresh token, never the token
    device_name TEXT,
    ip_address TEXT,
    user_agent TEXT,
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,                 -- set on logout / reuse detection
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX sessions_user_id_idx ON sessions (user_id);

-- ============================================================
-- verifications: OTP codes and password reset codes
-- ============================================================
CREATE TABLE verifications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    identifier TEXT NOT NULL,               -- the email or phone being verified
    purpose TEXT NOT NULL,                  -- 'verify_email', 'verify_phone', 'password_reset'
    code_hash TEXT NOT NULL,                -- hashed code, never the code itself
    attempts INT NOT NULL DEFAULT 0,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX verifications_lookup_idx ON verifications (identifier, purpose);
CREATE INDEX verifications_expires_at_idx ON verifications (expires_at);

-- ============================================================
-- updated_at triggers
-- ============================================================
CREATE TRIGGER users_updated_at BEFORE UPDATE ON users
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TRIGGER accounts_updated_at BEFORE UPDATE ON accounts
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TRIGGER sessions_updated_at BEFORE UPDATE ON sessions
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
