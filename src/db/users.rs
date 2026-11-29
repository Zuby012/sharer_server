use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// A user as returned to the client. Never includes the password hash
#[derive(serde::Serialize)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub nickname: Option<String>,
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub email_verified: bool,
    pub phone_verified: bool,
    pub date_of_birth: Option<NaiveDate>,
    pub image: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The data needed to create a user (already cleaned and validated).
pub struct NewUser<'a> {
    pub username: &'a str,
    pub nickname: Option<&'a str>,
    pub first_name: &'a str,
    pub last_name: &'a str,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub date_of_birth: Option<NaiveDate>,
}

/// Creates the user AND their password ("credential") account in one
/// transaction, so a failure can never leave a user without a login method.
pub async fn create_with_password(
    pool: &PgPool,
    new: NewUser<'_>,
    password_hash: &str,
) -> Result<User, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let user = sqlx::query_as!(
        User,
        r#"INSERT INTO users (username, nickname, first_name, last_name, email, phone, date_of_birth)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id, username, nickname, first_name, last_name, email, phone,
                     email_verified, phone_verified, date_of_birth, image,
                     created_at, updated_at"#,
        new.username,
        new.nickname,
        new.first_name,
        new.last_name,
        new.email,
        new.phone,
        new.date_of_birth
    )
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query!(
        r#"INSERT INTO accounts (user_id, provider_id, account_id, password_hash)
           VALUES ($1, 'credential', $2, $3)"#,
        user.id,
        user.id.to_string(),
        password_hash
    )
    .execute(&mut *tx)
    .await?;

    // if anything above returned early with `?`, the transaction is
    // rolled back automatically when `tx` is dropped
    tx.commit().await?;
    Ok(user)
}
