use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Inserts a follow edge. Returns `Some(created_at)` when a new row was
/// created, `None` when the pair already existed. That distinguishes a
/// fresh follow (emit notification) from an idempotent retry (do not).
pub async fn follow(
    pool: &PgPool,
    follower_id: Uuid,
    followee_id: Uuid,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    let row = sqlx::query!(
        r#"INSERT INTO follows (follower_id, followee_id)
           VALUES ($1, $2)
           ON CONFLICT DO NOTHING
           RETURNING created_at"#,
        follower_id,
        followee_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.created_at))
}

/// Removes a follow edge. Returns how many rows were deleted (0 or 1).
/// Never errors when the edge doesn't exist — the handler's 200 response
/// is the same either way.
pub async fn unfollow(
    pool: &PgPool,
    follower_id: Uuid,
    followee_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM follows WHERE follower_id = $1 AND followee_id = $2",
        follower_id,
        followee_id,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub async fn followers_count(pool: &PgPool, user_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM follows WHERE followee_id = $1"#,
        user_id,
    )
    .fetch_one(pool)
    .await
}

pub async fn following_count(pool: &PgPool, user_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM follows WHERE follower_id = $1"#,
        user_id,
    )
    .fetch_one(pool)
    .await
}

pub async fn is_following(
    pool: &PgPool,
    follower_id: Uuid,
    followee_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM follows
               WHERE follower_id = $1 AND followee_id = $2
           ) AS "exists!""#,
        follower_id,
        followee_id,
    )
    .fetch_one(pool)
    .await
}

/// One item in a follower / following list.
/// `follow_created_at` is used by the handler to build the next cursor;
/// it is not serialized to the client.
#[derive(serde::Serialize)]
pub struct FollowListItem {
    pub id: Uuid,
    pub username: String,
    pub nickname: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub image: Option<String>,
    pub is_following: bool,
    #[serde(skip_serializing)]
    pub follow_created_at: DateTime<Utc>,
}

/// Who follows `target_id`, newest follow first. `viewer_id` is used to
/// fill `is_following` per item: does the caller follow each listed user.
/// `cursor` is `(created_at, follower_id)` of the last row of the previous
/// page; `None` for the first page.
pub async fn list_followers(
    pool: &PgPool,
    target_id: Uuid,
    viewer_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<FollowListItem>, sqlx::Error> {
    let (cursor_ts, cursor_id) = match cursor {
        Some((ts, id)) => (Some(ts), Some(id)),
        None => (None, None),
    };

    sqlx::query_as!(
        FollowListItem,
        r#"SELECT
             u.id,
             u.username,
             u.nickname,
             u.first_name,
             u.last_name,
             u.image,
             EXISTS(
                 SELECT 1 FROM follows
                 WHERE follower_id = $4 AND followee_id = u.id
             ) AS "is_following!",
             f.created_at AS "follow_created_at!"
           FROM follows f
           JOIN users u ON u.id = f.follower_id
           WHERE f.followee_id = $1
             AND u.deleted_at IS NULL
             AND (
                 $2::timestamptz IS NULL
                 OR f.created_at < $2
                 OR (f.created_at = $2 AND f.follower_id < $3)
             )
           ORDER BY f.created_at DESC, f.follower_id DESC
           LIMIT $5"#,
        target_id,
        cursor_ts,
        cursor_id,
        viewer_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Who `target_id` follows, newest follow first. Same cursor convention.
pub async fn list_following(
    pool: &PgPool,
    target_id: Uuid,
    viewer_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<Vec<FollowListItem>, sqlx::Error> {
    let (cursor_ts, cursor_id) = match cursor {
        Some((ts, id)) => (Some(ts), Some(id)),
        None => (None, None),
    };

    sqlx::query_as!(
        FollowListItem,
        r#"SELECT
             u.id,
             u.username,
             u.nickname,
             u.first_name,
             u.last_name,
             u.image,
             EXISTS(
                 SELECT 1 FROM follows
                 WHERE follower_id = $4 AND followee_id = u.id
             ) AS "is_following!",
             f.created_at AS "follow_created_at!"
           FROM follows f
           JOIN users u ON u.id = f.followee_id
           WHERE f.follower_id = $1
             AND u.deleted_at IS NULL
             AND (
                 $2::timestamptz IS NULL
                 OR f.created_at < $2
                 OR (f.created_at = $2 AND f.followee_id < $3)
             )
           ORDER BY f.created_at DESC, f.followee_id DESC
           LIMIT $5"#,
        target_id,
        cursor_ts,
        cursor_id,
        viewer_id,
        limit,
    )
    .fetch_all(pool)
    .await
}
