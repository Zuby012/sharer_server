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
