use crate::{
    auth_middleware::AuthUser,
    db,
    error::ApiError,
    extractors::{AppPath, AppQuery},
    rate_limit::SearchLimit,
    state::AppState,
    validation,
};
use axum::{Extension, Json, extract::State};
use chrono::{DateTime, Utc};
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

pub async fn set_public_key() {}

pub async fn get_public_key() {}
