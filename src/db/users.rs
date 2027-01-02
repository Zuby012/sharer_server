use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// A user as returned to the client. Never includes the password hash
#[derive(serde::Serialize)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub nickname: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub email_verified: bool,
    pub phone_verified: bool,
    pub date_of_birth: Option<NaiveDate>,
    pub image: Option<String>,
    pub bio: Option<String>,   // ← new
    pub about: Option<String>, // ← new
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub banned_at: Option<DateTime<Utc>>,
    pub banned_until: Option<DateTime<Utc>>,
    pub ban_reason: Option<String>,
    pub profile_edited_at: Option<DateTime<Utc>>, // ← new
}
impl User {
    pub fn is_banned(&self) -> bool {
        self.banned_at.is_some() && self.banned_until.is_none_or(|until| until > Utc::now())
    }
}

/// Final profile values to write. `Option<&str>` / `Option<NaiveDate>` —
/// `None` means "leave unchanged" for nullable fields, or "no change" for
/// non-nullable ones. The handler computes these by merging the PATCH body
/// with the current user.
pub struct ProfileUpdate<'a> {
    pub username: &'a str,
    pub nickname: Option<&'a str>,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub date_of_birth: Option<NaiveDate>,
    pub bio: Option<&'a str>,
    pub about: Option<&'a str>,
    pub image: Option<&'a str>,
}

/// The data needed to create a user (already cleaned and validated).
pub struct NewUser<'a> {
    pub username: &'a str,
    pub nickname: Option<&'a str>,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub date_of_birth: Option<NaiveDate>,
}

/// The small public profile a search returns. Never includes email, phone,
/// date of birth, ban state, or any other internal column.
#[derive(serde::Serialize)]
pub struct UserSearchResult {
    pub id: Uuid,
    pub username: String,
    pub nickname: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub image: Option<String>,
}

/// A user profile as shown to OTHER logged-in users.
/// Deliberately excludes email, phone, date_of_birth, ban state,
/// deleted_at, updated_at and anything else private or internal.
#[derive(serde::Serialize)]
pub struct PublicProfile {
    pub id: Uuid,
    pub username: String,
    pub nickname: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub image: Option<String>,
    pub bio: Option<String>,
    pub about: Option<String>,
    pub created_at: DateTime<Utc>,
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
          bio, about,
          created_at, updated_at, deleted_at, banned_at, banned_until, ban_reason,
          profile_edited_at"#,
        new.username,
        new.nickname,
        new.first_name,
        new.last_name,
        new.email,
        new.phone,
        new.date_of_birth,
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

/// What login needs: which user matched, and their stored password hash.
pub struct Credential {
    pub user_id: Uuid,
    pub password_hash: String,
    pub banned_at: Option<DateTime<Utc>>,
    pub banned_until: Option<DateTime<Utc>>,
}

impl Credential {
    /// Banned if a ban was set and it hasn't expired (no end date = permanent).
    pub fn is_banned(&self) -> bool {
        self.banned_at.is_some() && self.banned_until.is_none_or(|until| until > Utc::now())
    }
}

/// Finds an active user by username, email OR phone, together with the hash of their password account.
/// Returns None if there is no such user.
///
/// `identifier` must already be trimmed and lowercased (the login handler does
/// this). `phone_candidate` is the phone-shaped form of `identifier` if one
/// could be derived (see `validation::normalize_phone_lookup`), so logins like
/// "+234 801 234 5678" match the stored "+2348012345678". When it is `None`,
/// the lookup falls back to comparing `u.phone` against `identifier` directly,
/// which simply won't match — no behaviour change for email/username logins.
pub async fn find_credential(
    pool: &PgPool,
    identifier: &str,
    phone_candidate: Option<&str>,
) -> Result<Option<Credential>, sqlx::Error> {
    sqlx::query_as!(
        Credential,
        r#"SELECT u.id AS user_id, a.password_hash AS "password_hash!", u.banned_at, u.banned_until
           FROM users u
           JOIN accounts a ON a.user_id = u.id AND a.provider_id = 'credential'
           WHERE u.deleted_at IS NULL
             AND (u.username = $1 OR u.email = $1 OR u.phone = COALESCE($2::text, $1::text))"#,
        identifier,
        phone_candidate,
    )
    .fetch_optional(pool)
    .await
}

/// Loads one active (not soft-deleted) user by id.
pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        r#"SELECT id, username, nickname, first_name, last_name, email, phone,
                  email_verified, phone_verified, date_of_birth, image, bio, about,
                  created_at, updated_at, deleted_at, banned_at, banned_until, ban_reason, profile_edited_at
           FROM users
           WHERE id = $1 AND deleted_at IS NULL"#,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Searches active users by username (partial, case-insensitive) OR phone
/// (exact, already normalised to E.164).
///
/// `username_pattern` must already be lowercased and wrapped as `%…%`
/// with LIKE wildcards escaped — see `escape_like` in the handler.
/// `phone_candidate` must be the E.164 form to match, or `None` when the
/// query does not look like a phone number.
pub async fn search(
    pool: &PgPool,
    username_pattern: &str,
    phone_candidate: Option<&str>,
    limit: i64,
) -> Result<Vec<UserSearchResult>, sqlx::Error> {
    sqlx::query_as!(
        UserSearchResult,
        r#"SELECT id, username, nickname, first_name, last_name, image
           FROM users
           WHERE deleted_at IS NULL
             AND NOT (banned_at IS NOT NULL
                      AND (banned_until IS NULL OR banned_until > now()))
             AND (
                 username ILIKE $1 ESCAPE '\'
                 OR ($2::text IS NOT NULL AND phone = $2)
             )
           ORDER BY username ASC
           LIMIT $3"#,
        username_pattern,
        phone_candidate,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Loads the public profile of an active user.
/// Returns None for a missing, soft-deleted, or banned user — the caller
/// answers all three with 404 so the response never reveals which case it is.
pub async fn find_public_profile(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<PublicProfile>, sqlx::Error> {
    sqlx::query_as!(
        PublicProfile,
        r#"SELECT id, username, nickname, first_name, last_name, image,
                  bio, about, created_at
           FROM users
           WHERE id = $1
             AND deleted_at IS NULL
             AND NOT (banned_at IS NOT NULL
                      AND (banned_until IS NULL OR banned_until > now()))"#,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Finds an active (not soft-deleted) user by email.
pub async fn find_by_email(pool: &PgPool, email: &str) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as!(
        User,
        r#"SELECT id, username, nickname, first_name, last_name, email, phone,
       email_verified, phone_verified, date_of_birth, image,
       bio, about,
       created_at, updated_at, deleted_at, banned_at, banned_until, ban_reason,
       profile_edited_at
FROM users WHERE email = $1 AND deleted_at IS NULL"#,
        email,
    )
    .fetch_optional(pool)
    .await
}

/// All usernames of active (not soft-deleted) users. Used once at
/// startup to populate the username bloom filter.
pub async fn all_active_usernames(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT username FROM users WHERE deleted_at IS NULL"#)
        .fetch_all(pool)
        .await
}

pub async fn username_exists(pool: &PgPool, username: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM users
               WHERE username = $1 AND deleted_at IS NULL
           ) AS "exists!""#,
        username,
    )
    .fetch_one(pool)
    .await
}

pub struct NewOAuthUser<'a> {
    pub username: &'a str,
    pub nickname: Option<&'a str>,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub email: Option<&'a str>,
    pub email_verified: bool,
    pub image: Option<&'a str>,
}

/// Creates a user and links the OAuth account in one transaction.
pub async fn create_with_oauth(
    pool: &PgPool,
    new: NewOAuthUser<'_>,
    provider_id: &str,
    account_id: &str,
) -> Result<User, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let user = sqlx::query_as!(
        User,
        r#"INSERT INTO users
               (username, nickname, first_name, last_name, email, email_verified, image)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           RETURNING id, username, nickname, first_name, last_name, email, phone,
                     email_verified, phone_verified, date_of_birth, image, bio, about,
                     created_at, updated_at, deleted_at, banned_at, banned_until, ban_reason,
                     profile_edited_at"#,
        new.username,
        new.nickname,
        new.first_name,
        new.last_name,
        new.email,
        new.email_verified,
        new.image,
    )
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query!(
        r#"INSERT INTO accounts (user_id, provider_id, account_id)
           VALUES ($1, $2, $3)"#,
        user.id,
        provider_id,
        account_id,
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(user)
}

/// Applies the update AND appends a history row — in one transaction, so
/// a history row exists if and only if the update committed.
///
/// `old` is the current `User` (loaded by the handler before calling).
/// Only the tracked fields are written to `user_profile_history`;
/// `image` is updated on `users` but excluded from history.
pub async fn update_profile_with_history(
    pool: &PgPool,
    user_id: Uuid,
    old: &User,
    new: ProfileUpdate<'_>,
) -> Result<User, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let updated = sqlx::query_as!(
        User,
        r#"UPDATE users SET
            username = $2,
            nickname = $3,
            first_name = $4,
            last_name = $5,
            date_of_birth = $6,
            bio = $7,
            about = $8,
            image = $9,
            profile_edited_at = now(),
            updated_at = now()
        WHERE id = $1
        RETURNING id, username, nickname, first_name, last_name, email, phone,
                  email_verified, phone_verified, date_of_birth, image,
                  bio, about,
                  created_at, updated_at, deleted_at, banned_at, banned_until, ban_reason,
                  profile_edited_at"#,
        user_id,
        new.username,
        new.nickname,
        new.first_name,
        new.last_name,
        new.date_of_birth,
        new.bio,
        new.about,
        new.image,
    )
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query!(
        r#"INSERT INTO user_profile_history
               (user_id, username, previous_username,
                nickname, previous_nickname,
                first_name, previous_first_name,
                last_name, previous_last_name,
                date_of_birth, previous_date_of_birth,
                bio, previous_bio,
                about, previous_about)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)"#,
        user_id,
        new.username,
        old.username,
        new.nickname,
        old.nickname.as_deref(),
        new.first_name,
        old.first_name.as_deref(),
        new.last_name,
        old.last_name.as_deref(),
        new.date_of_birth,
        old.date_of_birth,
        new.bio,
        old.bio.as_deref(),
        new.about,
        old.about.as_deref(),
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(updated)
}

/// Is this username available for `for_user` to use?
///
/// Unavailable when:
///   - another active user currently holds it, OR
///   - it appears as `previous_username` in another user's history.
///
/// `for_user = Uuid::nil()` means "anonymous" — no user matches, so
/// ANY current owner or history entry counts as taken. Use this for
/// registration and anonymous check-username.
///
/// `for_user = some_uuid` allows that user to reclaim their own
/// historical usernames (their own history entries are excluded).
pub async fn username_available(
    pool: &PgPool,
    username: &str,
    for_user: Uuid,
) -> Result<bool, sqlx::Error> {
    let current_taken = sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM users
               WHERE username = $1 AND deleted_at IS NULL AND id <> $2
           ) AS "exists!""#,
        username,
        for_user,
    )
    .fetch_one(pool)
    .await?;
    if current_taken {
        return Ok(false);
    }

    let history_taken = sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM user_profile_history
               WHERE previous_username = $1 AND user_id <> $2
           ) AS "exists!""#,
        username,
        for_user,
    )
    .fetch_one(pool)
    .await?;

    Ok(!history_taken)
}

/// All historical usernames across every user. Used once at startup to
/// populate the bloom filter — history usernames are permanently reserved,
/// so they belong in the "definitely taken" set just like current ones.
pub async fn all_previous_usernames(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT previous_username AS "previous_username!"
           FROM user_profile_history
           WHERE previous_username IS NOT NULL"#
    )
    .fetch_all(pool)
    .await
}
