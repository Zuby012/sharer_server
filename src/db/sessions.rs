use crate::error::ApiError;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// How long (seconds) a just-replaced refresh token is still tolerated.
/// Covers two tabs or requests refreshing with the same token at the same time.
/// Outside this window, replaying an old token revokes the session.
pub const ROTATION_GRACE_SECS: i64 = 10;

/// Creates a session row for a logged-in device and returns its id.
/// `device_id` is `Some` when the client sent an X-Device-Id on login
/// (or passed ?device_id on the OAuth start URL) — this is what allows
/// `devices::revoke` to later revoke this session.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    device_id: Option<Uuid>,
    token_hash: &str,
    device_name: Option<&str>,
    user_agent: Option<&str>,
    ip_address: Option<&str>,
    expires_at: DateTime<Utc>,
) -> Result<Uuid, ApiError> {
    let row = sqlx::query!(
        r#"INSERT INTO sessions (user_id, device_id, token_hash, device_name, user_agent, ip_address, expires_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id"#,
        user_id,
        device_id,
        token_hash,
        device_name,
        user_agent,
        ip_address,
        expires_at
    )
    .fetch_one(pool)
    .await
    .map_err(|e| {
        tracing::error!("create session failed: {e}");
        ApiError::Internal("could not create session".to_string())
    })?;

    Ok(row.id)
}

/// The session that a refresh token belonged to.
pub struct RotatedSession {
    pub session_id: Uuid,
    pub user_id: Uuid,
}

/// Swaps the session's refresh token for a new one in a SINGLE atomic query.
///
/// It only succeeds if the old token matches an active session
/// (not revoked, not expired) whose user is not deleted or banned.
/// The old hash is kept in `previous_token_hash` (and `rotated_at` records
/// when) so that a replay of the old token can be detected later.
/// The expiry slides forward, so users who keep using the app stay logged in.
///
/// Returns None if no active session matches.
pub async fn rotate(
    pool: &PgPool,
    old_hash: &str,
    new_hash: &str,
    new_expires_at: DateTime<Utc>,
) -> Result<Option<RotatedSession>, sqlx::Error> {
    sqlx::query_as!(
        RotatedSession,
        r#"UPDATE sessions s
           SET previous_token_hash = s.token_hash,
               token_hash = $2,
               expires_at = $3,
               rotated_at = now()
           FROM users u
           WHERE s.token_hash = $1
             AND u.id = s.user_id
             AND u.deleted_at IS NULL
             AND NOT (u.banned_at IS NOT NULL
                      AND (u.banned_until IS NULL OR u.banned_until > now()))
             AND s.revoked_at IS NULL
             AND s.expires_at > now()
           RETURNING s.id AS "session_id!", s.user_id AS "user_id!""#,
        old_hash,
        new_hash,
        new_expires_at
    )
    .fetch_optional(pool)
    .await
}

/// Finds the session whose refresh token was replaced only moments ago
/// (inside the grace window). This is the "two tabs at once" case: the
/// caller loses the race but is NOT an attacker, so nothing is revoked.
/// Changes nothing in the database.
pub async fn find_recently_rotated(
    pool: &PgPool,
    token_hash: &str,
) -> Result<Option<RotatedSession>, sqlx::Error> {
    sqlx::query_as!(
        RotatedSession,
        r#"SELECT s.id AS "session_id!", s.user_id AS "user_id!"
           FROM sessions s
           JOIN users u ON u.id = s.user_id
           WHERE s.previous_token_hash = $1
             AND s.rotated_at > now() - make_interval(secs => $2::float8)
             AND s.revoked_at IS NULL
             AND s.expires_at > now()
             AND u.deleted_at IS NULL
             AND NOT (u.banned_at IS NOT NULL
                      AND (u.banned_until IS NULL OR u.banned_until > now()))"#,
        token_hash,
        ROTATION_GRACE_SECS as f64
    )
    .fetch_optional(pool)
    .await
}

/// Reuse detection. Call this when a refresh token matched no active session
/// and is NOT inside the grace window. Returns the user id if a session was
/// revoked. Sessions rotated before `rotated_at` existed (NULL) count as
/// outside the window.
pub async fn revoke_if_reused(
    pool: &PgPool,
    token_hash: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let row = sqlx::query!(
        r#"UPDATE sessions
           SET revoked_at = now()
           WHERE previous_token_hash = $1
             AND revoked_at IS NULL
             AND (rotated_at IS NULL
                  OR rotated_at <= now() - make_interval(secs => $2::float8))
           RETURNING user_id"#,
        token_hash,
        ROTATION_GRACE_SECS as f64
    )
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| r.user_id))
}

/// Revokes the session that owns this refresh token (current or just-replaced).
/// Returns how many sessions were revoked (0 if the token is unknown or the
/// session is already revoked, which is not an error).
pub async fn revoke_by_token_hash(pool: &PgPool, token_hash: &str) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        r#"UPDATE sessions
           SET revoked_at = now()
           WHERE (token_hash = $1 OR previous_token_hash = $1)
             AND revoked_at IS NULL"#,
        token_hash
    )
    .execute(pool)
    .await?;

    Ok(result.rows_affected())
}

/// An active session, looked up by its CURRENT refresh token hash.
pub struct ActiveSession {
    pub session_id: Uuid,
    pub user_id: Uuid,
}

/// Finds the session for a refresh token WITHOUT changing anything.
/// Only the current token counts (a replaced token does not match), and the
/// session must be active: not revoked, not expired, user not deleted or banned.
pub async fn find_active_by_token_hash(
    pool: &PgPool,
    token_hash: &str,
) -> Result<Option<ActiveSession>, sqlx::Error> {
    sqlx::query_as!(
        ActiveSession,
        r#"SELECT s.id AS "session_id!", s.user_id AS "user_id!"
           FROM sessions s
           JOIN users u ON u.id = s.user_id
           WHERE s.token_hash = $1
             AND s.revoked_at IS NULL
             AND s.expires_at > now()
             AND u.deleted_at IS NULL
             AND NOT (u.banned_at IS NOT NULL
                      AND (u.banned_until IS NULL OR u.banned_until > now()))"#,
        token_hash
    )
    .fetch_optional(pool)
    .await
}

/// Is this session (taken from a valid access token) still usable right now?
/// Not revoked, not expired, and its user not deleted or banned.
/// Called on every protected request so logout, bans and deletions take
/// effect immediately instead of waiting for the access token to expire.
pub async fn is_active(
    pool: &PgPool,
    session_id: Uuid,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT EXISTS (
               SELECT 1
               FROM sessions s
               JOIN users u ON u.id = s.user_id
               WHERE s.id = $1
                 AND s.user_id = $2
                 AND s.revoked_at IS NULL
                 AND s.expires_at > now()
                 AND u.deleted_at IS NULL
                 AND NOT (u.banned_at IS NOT NULL
                          AND (u.banned_until IS NULL OR u.banned_until > now()))
           ) AS "active!""#,
        session_id,
        user_id
    )
    .fetch_one(pool)
    .await?;

    Ok(row.active)
}
