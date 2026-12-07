use crate::error::ApiError;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Creates a session row for a logged-in device and returns its id.
/// `token_hash` is the SHA-256 of the refresh token, never the token itself.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    token_hash: &str,
    device_name: Option<&str>,
    user_agent: Option<&str>,
    expires_at: DateTime<Utc>,
) -> Result<Uuid, ApiError> {
    let row = sqlx::query!(
        r#"INSERT INTO sessions (user_id, token_hash, device_name, user_agent, expires_at)
           VALUES ($1, $2, $3, $4, $5)
           RETURNING id"#,
        user_id,
        token_hash,
        device_name,
        user_agent,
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

/// The session that a refresh token belonged to, after rotation.
pub struct RotatedSession {
    pub session_id: Uuid,
    pub user_id: Uuid,
}

/// Swaps the session's refresh token for a new one in a SINGLE atomic query.
///
/// It only succeeds if the old token matches an active session
/// (not revoked, not expired) whose user is not deleted or banned.
/// The old hash is kept in `previous_token_hash` so that a replay of the
/// old token can be detected later. The expiry slides forward, so users
/// who keep using the app stay logged in.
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
               expires_at = $3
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

/// Reuse detection. Call this when a refresh token matched no active session.
/// Returns the user id if a session was revoked.
pub async fn revoke_if_reused(
    pool: &PgPool,
    token_hash: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let row = sqlx::query!(
        r#"UPDATE sessions
           SET revoked_at = now()
           WHERE previous_token_hash = $1
             AND revoked_at IS NULL
           RETURNING user_id"#,
        token_hash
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
