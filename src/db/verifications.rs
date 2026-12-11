// src/db/verifications.rs  (add `pub mod verifications;` to src/db.rs)

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// An active (unused, unexpired) code, as stored: only the hash, never the code.
pub struct Verification {
    pub id: Uuid,
    pub code_hash: String,
}

/// For rate limiting the sending of codes:
/// (seconds since the newest code was created, codes created in the last hour).
/// The first value is None when no code has ever been sent.
pub async fn recent_activity(
    pool: &PgPool,
    identifier: &str,
    purpose: &str,
) -> Result<(Option<i64>, i64), sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT
               EXTRACT(EPOCH FROM (now() - MAX(created_at)))::BIGINT AS seconds_since_last,
               COUNT(*) FILTER (WHERE created_at > now() - interval '1 hour') AS "sent_last_hour!"
           FROM verifications
           WHERE identifier = $1 AND purpose = $2"#,
        identifier,
        purpose
    )
    .fetch_one(pool)
    .await?;

    Ok((row.seconds_since_last, row.sent_last_hour))
}

/// Stores a new code. Older unused codes for the same email and purpose are
/// switched off first, so only the newest code can ever work.
pub async fn create(
    pool: &PgPool,
    identifier: &str,
    purpose: &str,
    code_hash: &str,
    expires_at: DateTime<Utc>,
) -> Result<Uuid, sqlx::Error> {
    let mut tx = pool.begin().await?;

    sqlx::query!(
        r#"UPDATE verifications
           SET used_at = now()
           WHERE identifier = $1 AND purpose = $2 AND used_at IS NULL"#,
        identifier,
        purpose
    )
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query!(
        r#"INSERT INTO verifications (identifier, purpose, code_hash, expires_at)
           VALUES ($1, $2, $3, $4)
           RETURNING id"#,
        identifier,
        purpose,
        code_hash,
        expires_at
    )
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row.id)
}

/// Removes a code (used when the email could not be sent, so the
/// resend cooldown does not punish the user for our failure).
pub async fn delete(pool: &PgPool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM verifications WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The newest code that is still usable for this email and purpose.
pub async fn find_active(
    pool: &PgPool,
    identifier: &str,
    purpose: &str,
) -> Result<Option<Verification>, sqlx::Error> {
    sqlx::query_as!(
        Verification,
        r#"SELECT id, code_hash
           FROM verifications
           WHERE identifier = $1
             AND purpose = $2
             AND used_at IS NULL
             AND expires_at > now()
           ORDER BY created_at DESC
           LIMIT 1"#,
        identifier,
        purpose
    )
    .fetch_optional(pool)
    .await
}

/// Counts one guess BEFORE the code is compared. It is a single atomic query,
/// so many guesses sent at the same moment cannot sneak past the limit.
/// Returns false once `max_attempts` guesses were used: the code is dead.
pub async fn register_attempt(
    pool: &PgPool,
    id: Uuid,
    max_attempts: i32,
) -> Result<bool, sqlx::Error> {
    let row = sqlx::query!(
        r#"UPDATE verifications
           SET attempts = attempts + 1
           WHERE id = $1 AND used_at IS NULL AND attempts < $2
           RETURNING attempts"#,
        id,
        max_attempts
    )
    .fetch_optional(pool)
    .await?;

    Ok(row.is_some())
}

/// Marks the code as used AND the user's email as verified, in one transaction.
/// Returns false (and changes nothing) if the code was already used or the
/// user's email is no longer the one that was verified.
pub async fn complete_email_verification(
    pool: &PgPool,
    verification_id: Uuid,
    user_id: Uuid,
    email: &str,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let used = sqlx::query!(
        "UPDATE verifications SET used_at = now() WHERE id = $1 AND used_at IS NULL",
        verification_id
    )
    .execute(&mut *tx)
    .await?;

    if used.rows_affected() == 0 {
        return Ok(false); // dropping `tx` rolls everything back
    }

    let updated = sqlx::query!(
        r#"UPDATE users
           SET email_verified = TRUE
           WHERE id = $1 AND email = $2 AND deleted_at IS NULL"#,
        user_id,
        email
    )
    .execute(&mut *tx)
    .await?;

    if updated.rows_affected() == 0 {
        return Ok(false);
    }

    tx.commit().await?;
    Ok(true)
}