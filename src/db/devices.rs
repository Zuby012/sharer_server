use chrono::{DateTime, Utc};
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(serde::Serialize)]
pub struct DeviceSummary {
    pub device_id: Uuid,
    pub name: Option<String>,
    pub public_key: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(serde::Serialize)]
pub struct DeviceKeyEntry {
    pub device_id: Uuid,
    pub public_key: String,
}

pub struct RegisterResult {
    pub device_id: Uuid,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub enum RevokeResult {
    Revoked,
    AlreadyRevoked,
    NotFound,
    NotYours,
}

/// Registers or updates a device.
/// Returns Ok(None) if `device_id` is owned by a different user.
pub async fn register_or_update(
    pool: &PgPool,
    user_id: Uuid,
    device_id: Uuid,
    public_key: &str,
    name: Option<&str>,
) -> Result<Option<RegisterResult>, sqlx::Error> {
    // ownership check first — a device owned by someone else must not be
    // silently upserted (would steal it)
    let owner = sqlx::query_scalar!(
        r#"SELECT user_id FROM devices WHERE device_id = $1"#,
        device_id,
    )
    .fetch_optional(pool)
    .await?;

    if let Some(owner_id) = owner {
        if owner_id != user_id {
            return Ok(None);
        }
    }

    let row = sqlx::query!(
        r#"INSERT INTO devices (device_id, user_id, public_key, name)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (device_id) DO UPDATE SET
               public_key = EXCLUDED.public_key,
               name = COALESCE(EXCLUDED.name, devices.name),
               last_seen_at = now(),
               revoked_at = NULL
           RETURNING device_id, name, created_at"#,
        device_id,
        user_id,
        public_key,
        name,
    )
    .fetch_one(pool)
    .await?;

    Ok(Some(RegisterResult {
        device_id: row.device_id,
        name: row.name,
        created_at: row.created_at,
    }))
}

pub async fn list_active(pool: &PgPool, user_id: Uuid) -> Result<Vec<DeviceSummary>, sqlx::Error> {
    sqlx::query_as!(
        DeviceSummary,
        r#"SELECT device_id, name, public_key, created_at, last_seen_at
           FROM devices
           WHERE user_id = $1 AND revoked_at IS NULL
           ORDER BY last_seen_at DESC"#,
        user_id,
    )
    .fetch_all(pool)
    .await
}

/// Revokes a device and every session that was opened on it, in a single
/// transaction.
///
/// The `AND user_id = $2` on the sessions update is defense-in-depth:
/// a session's `device_id` should always belong to the session's own
/// user, but a mismatched row would still not be revoked by mistake.
pub async fn revoke(
    pool: &PgPool,
    user_id: Uuid,
    device_id: Uuid,
) -> Result<RevokeResult, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let row = sqlx::query!(
        r#"SELECT user_id, revoked_at FROM devices WHERE device_id = $1"#,
        device_id,
    )
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        return Ok(RevokeResult::NotFound);
    };
    if row.user_id != user_id {
        return Ok(RevokeResult::NotYours);
    }
    if row.revoked_at.is_some() {
        return Ok(RevokeResult::AlreadyRevoked);
    }

    sqlx::query!(
        "UPDATE devices SET revoked_at = now() WHERE device_id = $1",
        device_id,
    )
    .execute(&mut *tx)
    .await?;

    sqlx::query!(
        r#"UPDATE sessions
           SET revoked_at = now()
           WHERE device_id = $1
             AND user_id = $2
             AND revoked_at IS NULL"#,
        device_id,
        user_id,
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(RevokeResult::Revoked)
}

/// Active device public keys for any user.
/// Ok(None) = user does not exist / banned / soft-deleted.
/// Ok(Some(vec![])) = user exists but has no active devices.
pub async fn keys_for_user(
    pool: &PgPool,
    target_user_id: Uuid,
) -> Result<Option<Vec<DeviceKeyEntry>>, sqlx::Error> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM users
               WHERE id = $1
                 AND deleted_at IS NULL
                 AND NOT (banned_at IS NOT NULL
                          AND (banned_until IS NULL OR banned_until > now()))
           ) AS "exists!""#,
        target_user_id,
    )
    .fetch_one(pool)
    .await?;

    if !exists {
        return Ok(None);
    }

    let devices = sqlx::query_as!(
        DeviceKeyEntry,
        r#"SELECT device_id, public_key
           FROM devices
           WHERE user_id = $1 AND revoked_at IS NULL
           ORDER BY created_at ASC"#,
        target_user_id,
    )
    .fetch_all(pool)
    .await?;

    Ok(Some(devices))
}

/// Bulk key fetch for group encryption.
/// Every requested user_id appears as a key in the map (empty vec for
/// users that don't exist / are banned / have no devices).
pub async fn bulk_keys_for_users(
    pool: &PgPool,
    user_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<DeviceKeyEntry>>, sqlx::Error> {
    let mut map: HashMap<Uuid, Vec<DeviceKeyEntry>> =
        user_ids.iter().map(|id| (*id, Vec::new())).collect();

    if user_ids.is_empty() {
        return Ok(map);
    }

    let devices = sqlx::query!(
        r#"SELECT d.device_id, d.user_id, d.public_key
           FROM devices d
           JOIN users u ON u.id = d.user_id
           WHERE d.user_id = ANY($1::uuid[])
             AND d.revoked_at IS NULL
             AND u.deleted_at IS NULL
             AND NOT (u.banned_at IS NOT NULL
                      AND (u.banned_until IS NULL OR u.banned_until > now()))
           ORDER BY d.user_id, d.created_at ASC"#,
        user_ids,
    )
    .fetch_all(pool)
    .await?;

    for d in devices {
        map.entry(d.user_id).or_default().push(DeviceKeyEntry {
            device_id: d.device_id,
            public_key: d.public_key,
        });
    }

    Ok(map)
}

pub async fn is_active_device(
    pool: &PgPool,
    device_id: Uuid,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM devices
               WHERE device_id = $1 AND user_id = $2 AND revoked_at IS NULL
           ) AS "exists!""#,
        device_id,
        user_id,
    )
    .fetch_one(pool)
    .await
}