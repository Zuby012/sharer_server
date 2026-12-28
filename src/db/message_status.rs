use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Records the initial 'sent' status for a direct message.
/// Called for EVERY direct message, online or offline.
/// Idempotent on `id` — a sender retry does NOT overwrite an existing
/// row, so a status that already advanced to delivered/viewed is never
/// regressed.
pub async fn insert_sent(
    pool: &PgPool,
    id: &str,
    sender_id: Uuid,
    recipient_id: Uuid,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"INSERT INTO message_status (id, sender_id, recipient_id, created_at)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (id) DO NOTHING"#,
        id,
        sender_id,
        recipient_id,
        created_at,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Delivered: only from 'sent'. A late delivered after viewed updates
/// zero rows and emits nothing — no regression.
/// Returns (id, sender_id) for every row that actually changed.
pub async fn mark_delivered(
    pool: &PgPool,
    ids: &[String],
    recipient_id: Uuid,
) -> Result<Vec<(String, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"UPDATE message_status
           SET status = 'delivered'
           WHERE id = ANY($1::text[])
             AND recipient_id = $2
             AND status = 'sent'
           RETURNING id, sender_id"#,
        ids,
        recipient_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.sender_id)).collect())
}

/// Viewed: from 'sent' OR 'delivered'. B can open the chat with the
/// message already on screen, in which case delivered was never ack'd
/// and viewed lands directly. Never regresses viewed → viewed/delivered.
pub async fn mark_viewed(
    pool: &PgPool,
    ids: &[String],
    recipient_id: Uuid,
) -> Result<Vec<(String, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"UPDATE message_status
           SET status = 'viewed'
           WHERE id = ANY($1::text[])
             AND recipient_id = $2
             AND status IN ('sent', 'delivered')
           RETURNING id, sender_id"#,
        ids,
        recipient_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.sender_id)).collect())
}

#[derive(serde::Serialize)]
pub struct OutgoingStatus {
    pub id: String,
    pub status: String,
}

/// Statuses of messages this user SENT that changed since `since`.
/// Used by the sync endpoint so the sender's dots catch up after a
/// reconnect (yellow → orange → green).
pub async fn fetch_outgoing_status_since(
    pool: &PgPool,
    sender_id: Uuid,
    since: DateTime<Utc>,
) -> Result<Vec<OutgoingStatus>, sqlx::Error> {
    sqlx::query_as!(
        OutgoingStatus,
        r#"SELECT id, status FROM message_status
           WHERE sender_id = $1
             AND updated_at > $2
             AND expires_at > now()
           ORDER BY updated_at ASC"#,
        sender_id,
        since,
    )
    .fetch_all(pool)
    .await
}

/// Deletes `message_status` rows that have reached the terminal `viewed`
/// state. Called after the sender syncs — they already received the final
/// status, so the row is no longer needed.
///
/// Never deletes `sent` or `delivered` rows: those can still transition
/// (recipient may mark delivered or viewed later), and `mark_delivered` /
/// `mark_viewed` need the row to exist to emit `message:status` to the
/// sender.
pub async fn delete_viewed(
    pool: &PgPool,
    ids: &[String],
    sender_id: Uuid,
) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }
    let result = sqlx::query!(
        r#"DELETE FROM message_status
           WHERE id = ANY($1::text[])
             AND sender_id = $2
             AND status = 'viewed'"#,
        ids,
        sender_id,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
