use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::socket::IncomingMessage;

/// Inserts a message. Idempotent on `id` — a sender retry with the
/// same id does not create a second row. Caller supplies `created_at`
/// so the DB row, the emit, and the ack all carry the same timestamp.
pub async fn insert(
    pool: &PgPool,
    id: &str,
    kind: &str,
    sender_id: Uuid,
    recipient_id: Option<Uuid>,
    group_id: Option<Uuid>,
    body: &str,
    image_url: Option<&str>,
    created_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"INSERT INTO messages (id, kind, sender_id, recipient_id, group_id, body, image_url, created_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           ON CONFLICT (id) DO NOTHING"#,
        id,
        kind,
        sender_id,
        recipient_id,
        group_id,
        body,
        image_url,
        created_at,
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct MessageRow {
    id: String,
    kind: String,
    sender_id: Uuid,
    body: String,
    image_url: Option<String>,
    created_at: DateTime<Utc>,
    sender_username: Option<String>,
    sender_nickname: Option<String>,
    sender_image: Option<String>,
    group_id: Option<Uuid>,
    group_name: Option<String>,
    group_image: Option<String>,
}

/// All messages this user should have missed, sent after `since`.
///
/// Returns:
///   * direct messages where this user is the recipient, and
///   * group messages in groups the user belongs to — but only ones
///     sent at or after the user joined (so new members don't get
///     old history they were never part of).
///
/// Results are ordered oldest-first so the client can insert them
/// into SQLocal in order.
pub async fn fetch_since(
    pool: &PgPool,
    user_id: Uuid,
    since: DateTime<Utc>,
) -> Result<Vec<IncomingMessage>, sqlx::Error> {
    let rows = sqlx::query_as!(
        MessageRow,
        r#"SELECT
               m.id,
               m.kind,
               m.sender_id,
               m.body,
               m.image_url,
               m.created_at,
               u.username AS "sender_username?",
               u.nickname AS "sender_nickname?",
               u.image    AS "sender_image?",
               m.group_id,
               g.name     AS "group_name?",
               g.image    AS "group_image?"
           FROM messages m
           LEFT JOIN users u ON u.id = m.sender_id
           LEFT JOIN groups g ON g.id = m.group_id
           WHERE m.created_at > $1
             AND m.expires_at > now()
             AND (
                 (m.kind = 'direct' AND m.recipient_id = $2)
                 OR (m.kind = 'group' AND EXISTS (
                     SELECT 1 FROM group_members gm
                     WHERE gm.group_id = m.group_id
                       AND gm.user_id = $2
                       AND gm.joined_at <= m.created_at
                 ))
             )
           ORDER BY m.created_at ASC"#,
        since,
        user_id,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(Into::into).collect())
}

impl From<MessageRow> for IncomingMessage {
    fn from(r: MessageRow) -> Self {
        let (chat, chat_name, chat_image) = if r.kind == "direct" {
            (
                r.sender_id.to_string(),
                r.sender_nickname
                    .or(r.sender_username)
                    .unwrap_or_else(|| r.sender_id.to_string()),
                r.sender_image,
            )
        } else {
            (
                r.group_id.map(|g| g.to_string()).unwrap_or_default(),
                r.group_name.unwrap_or_else(|| "Unknown group".to_string()),
                r.group_image,
            )
        };

        IncomingMessage {
            id: r.id,
            kind: r.kind,
            chat,
            chat_name,
            chat_image,
            sender_id: r.sender_id.to_string(),
            body: r.body,
            image_url: r.image_url,
            created_at: r
                .created_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }
}

/// Deletes the specific messages that were just returned by `fetch_since`.
/// Scoped to the recipient and to `kind = 'direct'` so a bug can never
/// delete another user's messages, and group messages (when the group
/// feature is re-enabled) are left for the 30-day purge.
///
/// Idempotent: deleting already-deleted IDs is a no-op.
pub async fn delete_delivered(
    pool: &PgPool,
    ids: &[String],
    recipient_id: Uuid,
) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }
    let result = sqlx::query!(
        r#"DELETE FROM messages
           WHERE id = ANY($1::text[])
             AND recipient_id = $2
             AND kind = 'direct'"#,
        ids,
        recipient_id,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
