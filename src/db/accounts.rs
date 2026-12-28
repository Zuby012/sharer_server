use sqlx::PgPool;
use uuid::Uuid;

pub struct OAuthAccount {
    pub user_id: Uuid,
}

/// Finds the local user linked to this provider account.
pub async fn find_by_provider(
    pool: &PgPool,
    provider_id: &str,
    account_id: &str,
) -> Result<Option<OAuthAccount>, sqlx::Error> {
    sqlx::query_as!(
        OAuthAccount,
        r#"SELECT user_id FROM accounts
           WHERE provider_id = $1 AND account_id = $2"#,
        provider_id,
        account_id,
    )
    .fetch_optional(pool)
    .await
}

/// Links an OAuth provider account to an existing local user.
/// Idempotent on (user_id, provider_id) — the unique constraint
/// makes a duplicate link a no-op.
pub async fn link_existing_user(
    pool: &PgPool,
    user_id: Uuid,
    provider_id: &str,
    account_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"INSERT INTO accounts (user_id, provider_id, account_id)
           VALUES ($1, $2, $3)
           ON CONFLICT (user_id, provider_id) DO NOTHING"#,
        user_id,
        provider_id,
        account_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}
