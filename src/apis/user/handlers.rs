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

/// PATCH /api/user/me
///
/// Partial profile update. All fields are optional; only provided
/// fields are validated and written. Null or `""` clears a nullable
/// field. The whole request is rejected as a no-op if it would not
/// actually change anything.
///
/// After a successful edit, the user is in a 30-day cooldown during
/// which further PATCH attempts return `429`. The response of a
/// successful PATCH includes the updated `profile_edited_at`, so the
/// frontend can compute the next allowed time as
/// `profile_edited_at + 30 days`.
pub async fn patch_me(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppJson(body): AppJson<PatchMeRequest>,
) -> Result<Json<db::users::User>, ApiError> {
    // ---- 1. Load the current user ----
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or(ApiError::NotFound)?;

    // ---- 2. Cooldown check ----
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

    // ---- 3. Validate each provided field ----
    // Normalise: None = absent (no change); Some("") = clear; Some(v) = set.
    let nickname = body
        .nickname
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::nickname(t)
            }
        })
        .transpose()?;

    let first_name = body
        .first_name
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::name(t, "first name")
            }
        })
        .transpose()?;

    let last_name = body
        .last_name
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::name(t, "last name")
            }
        })
        .transpose()?;

    let bio = body
        .bio
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::bio(t)
            }
        })
        .transpose()?;

    let about = body
        .about
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::about(t)
            }
        })
        .transpose()?;

    let image = body
        .image
        .map(|v| {
            let t = v.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                validation::image(t)
            }
        })
        .transpose()?;

    // date_of_birth: absent = no change; null or "" = clear;
    // "YYYY-MM-DD" = parse and validate.
    let (dob_provided, dob) = match body.date_of_birth.as_deref() {
        None => (false, None),
        Some(s) if s.trim().is_empty() => (true, None),
        Some(s) => {
            let date = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| {
                ApiError::BadRequest("date_of_birth must be YYYY-MM-DD".to_string())
            })?;
            if date > Utc::now().date_naive() {
                return Err(ApiError::BadRequest(
                    "date_of_birth cannot be in the future".to_string(),
                ));
            }
            (true, Some(date))
        }
    };

    // username: absent = no change; non-nullable — empty/null is an error.
    let username = match body.username.as_deref() {
        None => None,
        Some(s) if s.trim().is_empty() => {
            return Err(ApiError::BadRequest("username cannot be empty".to_string()));
        }
        Some(s) => Some(validation::username(s)?),
    };

    // ---- 4. Reject no-op requests (don't burn the cooldown) ----
    let mut will_change = false;

    // Compare "what the field will become" with "what it is now".
    if let Some(v) = &nickname {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.nickname.as_deref() {
            will_change = true;
        }
    }

    if let Some(v) = &first_name {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.first_name.as_deref() {
            will_change = true;
        }
    }

    if let Some(v) = &last_name {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.last_name.as_deref() {
            will_change = true;
        }
    }

    if let Some(v) = &bio {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.bio.as_deref() {
            will_change = true;
        }
    }

    if let Some(v) = &about {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.about.as_deref() {
            will_change = true;
        }
    }

    if let Some(v) = &image {
        let new_val: Option<&str> = if v.is_empty() { None } else { Some(v.as_str()) };
        if new_val != user.image.as_deref() {
            will_change = true;
        }
    }
    if dob_provided && dob != user.date_of_birth {
        will_change = true;
    }
    if let Some(new_u) = &username {
        if new_u != &user.username {
            will_change = true;
        }
    }

    if !will_change {
        return Err(ApiError::BadRequest("no changes detected".to_string()));
    }

    // ---- 5. Persist ----
    let updated = db::users::update_profile(
        &state.db,
        auth.user_id,
        nickname.as_deref(),
        first_name.as_deref(),
        last_name.as_deref(),
        bio.as_deref(),
        about.as_deref(),
        image.as_deref(),
        dob_provided,
        dob,
        username.as_deref(),
    )
    .await?;

    // ---- 6. If username changed, update the bloom filter ----
    // The old username stays in the filter (bloom cannot remove) — a
    // check-username call for it will fall through to the DB and
    // correctly report it as available. The new username must be added
    // so it starts appearing as "maybe taken" if someone else checks.
    if let Some(new_u) = &username {
        if new_u != &user.username {
            state.username_bloom.insert(new_u);
        }
    }

    tracing::info!("user {} updated their profile", auth.user_id);
    Ok(Json(updated))
}

pub async fn set_public_key() {}

pub async fn get_public_key() {}
