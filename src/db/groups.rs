use sqlx::PgPool;
use uuid::Uuid;

pub struct Group {
    pub id: Uuid,
    pub name: String,
    pub image: Option<String>,
}

pub async fn memberships_for_user(pool: &PgPool, user_id: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT group_id FROM group_members WHERE user_id = $1"#,
        user_id
    )
    .fetch_all(pool)
    .await
}

pub async fn is_member(pool: &PgPool, group_id: Uuid, user_id: Uuid) -> Result<bool, sqlx::Error> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM group_members
               WHERE group_id = $1 AND user_id = $2
           ) AS "exists!""#,
        group_id,
        user_id
    )
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn find_by_id(pool: &PgPool, group_id: Uuid) -> Result<Option<Group>, sqlx::Error> {
    sqlx::query_as!(
        Group,
        r#"SELECT id, name, image FROM groups WHERE id = $1"#,
        group_id
    )
    .fetch_optional(pool)
    .await
}

/// All user ids belonging to a group, in no particular order.
/// Used by the send handler to decide whether any member is offline.
pub async fn members_of(pool: &PgPool, group_id: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT user_id FROM group_members WHERE group_id = $1"#,
        group_id
    )
    .fetch_all(pool)
    .await
}
