use crate::{
    auth_middleware::AuthUser,
    db,
    error::ApiError,
    extractors::{AppJson, AppPath, AppQuery},
    rate_limit::SearchLimit,
    state::AppState,
    validation,
};
use axum::{Extension, Json, extract::State};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

#[derive(Serialize)]
pub struct ProfileResponse {
    #[serde(flatten)]
    pub profile: db::users::PublicProfile,
    pub followers_count: i64,
    pub following_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posts_count: Option<i64>,
    pub is_following: bool,
    pub is_self: bool,
}

//#########################################################################################################################
/// GET /app/me
/// Returns the authenticated user's profile. Never includes the password hash.
pub async fn get_me(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
) -> Result<Json<db::users::User>, ApiError> {
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(user))
}

//###################################################################################################################
/// Escapes the SQL LIKE metacharacters `%`, `_`, and `\` so the user's
/// input is treated as literal text. Used together with `ESCAPE '\'`
/// in the query.
fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
/// GET /app/search/users?q=…
/// Finds active users by username (partial) or phone (exact).
pub async fn search_users(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    _limit: SearchLimit,
    AppQuery(params): AppQuery<SearchQuery>,
) -> Result<Json<Vec<db::users::UserSearchResult>>, ApiError> {
    let q = params.q.trim().to_lowercase();

    // 1-2 character queries match too many rows and are useless as usernames
    // (usernames are at least 3 chars) or phones (at least 8 digits after +).
    if q.len() < 3 {
        return Ok(Json(Vec::new()));
    }

    let pattern = format!("%{}%", escape_like(&q));
    let phone_candidate = validation::normalize_phone_lookup(&q);

    const LIMIT: i64 = 20;
    let results = db::users::search(&state.db, &pattern, phone_candidate.as_deref(), LIMIT).await?;

    tracing::info!(
        "user {} searched for {:?} -> {} result(s)",
        auth.user_id,
        params.q,
        results.len()
    );

    Ok(Json(results))
}
//#########################################################################################################################
/// GET /api/user/{id}
/// Public profile plus follow data. `is_following` is per-caller;
/// `is_self` is true when the caller is the profile being viewed.
pub async fn get_user_profile(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
) -> Result<Json<ProfileResponse>, ApiError> {
    let profile = db::users::find_public_profile(&state.db, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let is_self = user_id == auth.user_id;
    let followers_count = db::follows::followers_count(&state.db, user_id).await?;
    let following_count = db::follows::following_count(&state.db, user_id).await?;
    let is_following = if is_self {
        false
    } else {
        db::follows::is_following(&state.db, auth.user_id, user_id).await?
    };

    Ok(Json(ProfileResponse {
        profile,
        followers_count,
        following_count,
        posts_count: None, // no posts system yet — omit from JSON
        is_following,
        is_self,
    }))
}

#[derive(serde::Deserialize)]
pub struct ListQuery {
    cursor: Option<String>,
    limit: Option<i64>,
}

#[derive(serde::Serialize)]
pub struct FollowersListResponse {
    pub followers: Vec<db::follows::FollowListItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(serde::Serialize)]
pub struct FollowingListResponse {
    pub following: Vec<db::follows::FollowListItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

fn encode_cursor(ts: DateTime<Utc>, id: Uuid) -> String {
    format!("{}|{}", ts.timestamp_micros(), id)
}

fn decode_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid), ApiError> {
    let (ts_str, id_str) = cursor
        .split_once('|')
        .ok_or_else(|| ApiError::BadRequest("invalid cursor".to_string()))?;
    let micros: i64 = ts_str
        .parse()
        .map_err(|_| ApiError::BadRequest("invalid cursor".to_string()))?;
    let ts = DateTime::from_timestamp_micros(micros)
        .ok_or_else(|| ApiError::BadRequest("invalid cursor".to_string()))?;
    let id =
        Uuid::parse_str(id_str).map_err(|_| ApiError::BadRequest("invalid cursor".to_string()))?;
    Ok((ts, id))
}

/// GET /api/user/{id}/followers?cursor=…&limit=20
pub async fn list_followers(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<ListQuery>,
) -> Result<Json<FollowersListResponse>, ApiError> {
    if db::users::find_public_profile(&state.db, user_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }

    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let cursor = match params.cursor.as_deref() {
        Some(s) => Some(decode_cursor(s)?),
        None => None,
    };

    // Fetch one extra row to detect whether there are more pages.
    let mut items =
        db::follows::list_followers(&state.db, user_id, auth.user_id, cursor, limit + 1).await?;

    let next_cursor = if items.len() as i64 > limit {
        items.truncate(limit as usize);
        items
            .last()
            .map(|last| encode_cursor(last.follow_created_at, last.id))
    } else {
        None
    };

    Ok(Json(FollowersListResponse {
        followers: items,
        next_cursor,
    }))
}

/// GET /api/user/{id}/following?cursor=…&limit=20
pub async fn list_following(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<ListQuery>,
) -> Result<Json<FollowingListResponse>, ApiError> {
    if db::users::find_public_profile(&state.db, user_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }

    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let cursor = match params.cursor.as_deref() {
        Some(s) => Some(decode_cursor(s)?),
        None => None,
    };

    let mut items =
        db::follows::list_following(&state.db, user_id, auth.user_id, cursor, limit + 1).await?;

    let next_cursor = if items.len() as i64 > limit {
        items.truncate(limit as usize);
        items
            .last()
            .map(|last| encode_cursor(last.follow_created_at, last.id))
    } else {
        None
    };

    Ok(Json(FollowingListResponse {
        following: items,
        next_cursor,
    }))
}

/// Deserializer that maps JSON `null` to `Some("")` so the handler can
/// distinguish "field present and null (clear)" from "field absent (no
/// change)". Without this, `Option<String>` treats both as `None`.
fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let opt: Option<String> = Option::deserialize(deserializer)?;
    Ok(match opt {
        None => Some(String::new()), // null → clear sentinel
        Some(s) => Some(s),          // string → value
    })
}

/// `Some("")` → `None` (clear)   `Some(v)` → `Some(v)`
/// `None` never reaches this helper — the callers use `if let Some(v) = …`
/// before calling it. Included for completeness.
fn norm_str(opt: &Option<String>) -> Option<&str> {
    match opt {
        None => None,
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s.as_str()),
    }
}

#[derive(Deserialize)]
pub struct PatchMeRequest {
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    nickname: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    first_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    last_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    bio: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    about: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    image: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    date_of_birth: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_string")]
    username: Option<String>,
}

const PROFILE_EDIT_COOLDOWN_DAYS: i64 = 30;

pub async fn patch_me(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppJson(body): AppJson<PatchMeRequest>,
) -> Result<Json<db::users::User>, ApiError> {
    // ---- 1. Load current user ----
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or(ApiError::NotFound)?;

    // ---- 2. Cooldown ----
    if let Some(last_edit) = user.profile_edited_at {
        let next_allowed = last_edit + Duration::days(PROFILE_EDIT_COOLDOWN_DAYS);
        if Utc::now() < next_allowed {
            return Err(ApiError::TooManyRequests(format!(
                "profile can only be edited once every {} days. Next edit allowed at {}",
                PROFILE_EDIT_COOLDOWN_DAYS,
                next_allowed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            )));
        }
    }

    // ---- 3. Validate + merge request into final values ----
    let new_nickname: Option<String> = match body.nickname {
        None => user.nickname.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(validation::nickname(v.trim())?),
    };

    let new_first_name: Option<String> = match body.first_name {
        None => user.first_name.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(validation::name(v.trim(), "first name")?),
    };

    let new_last_name: Option<String> = match body.last_name {
        None => user.last_name.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(validation::name(v.trim(), "last name")?),
    };

    let new_bio: Option<String> = match body.bio {
        None => user.bio.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(validation::bio(v.trim())?),
    };

    let new_about: Option<String> = match body.about {
        None => user.about.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(validation::about(v.trim())?),
    };

    let new_image: Option<String> = match body.image {
        None => user.image.clone(),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => {
            let cleaned = validation::image(v.trim())?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
    };

    let new_dob: Option<NaiveDate> = match body.date_of_birth {
        None => user.date_of_birth,
        Some(v) if v.trim().is_empty() => None,
        Some(v) => {
            let date = NaiveDate::parse_from_str(v.trim(), "%Y-%m-%d").map_err(|_| {
                ApiError::BadRequest("date_of_birth must be YYYY-MM-DD".to_string())
            })?;
            if date > Utc::now().date_naive() {
                return Err(ApiError::BadRequest(
                    "date_of_birth cannot be in the future".to_string(),
                ));
            }
            Some(date)
        }
    };

    let new_username: String = match body.username {
        None => user.username.clone(),
        Some(v) if v.trim().is_empty() => {
            return Err(ApiError::BadRequest("username cannot be empty".to_string()));
        }
        Some(v) => validation::username(v.trim())?,
    };

    // ---- 4. Diff — reject no-op requests (don't burn the cooldown) ----
    let username_changed = new_username != user.username;
    let changed = username_changed
        || new_nickname != user.nickname
        || new_first_name != user.first_name
        || new_last_name != user.last_name
        || new_bio != user.bio
        || new_about != user.about
        || new_image != user.image
        || new_dob != user.date_of_birth;

    if !changed {
        return Err(ApiError::BadRequest("no changes detected".to_string()));
    }

    // ---- 5. If username changed, check availability (with reclaim) ----
    if username_changed {
        // for_user = self → allows reclaiming own previous usernames,
        // blocks any other user's current or previous usernames.
        if !db::users::username_available(&state.db, &new_username, auth.user_id).await? {
            return Err(ApiError::Conflict("username already taken".to_string()));
        }
    }

    // ---- 6. Update users + append history, one transaction ----
    let update = db::users::ProfileUpdate {
        username: &new_username,
        nickname: new_nickname.as_deref(),
        first_name: new_first_name.as_deref(),
        last_name: new_last_name.as_deref(),
        date_of_birth: new_dob,
        bio: new_bio.as_deref(),
        about: new_about.as_deref(),
        image: new_image.as_deref(),
    };

    let updated =
        db::users::update_profile_with_history(&state.db, auth.user_id, &user, update).await?;

    // ---- 7. Bloom filter — new username is now taken ----
    if username_changed {
        state.username_bloom.insert(&new_username);
    }

    tracing::info!("user {} updated their profile", auth.user_id);
    Ok(Json(updated))
}

pub async fn set_public_key() {}

pub async fn get_public_key() {}
