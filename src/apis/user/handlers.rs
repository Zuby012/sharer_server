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
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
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
/// GET /app/users/{id}
/// Returns the public profile of another user. Private columns
/// (email, phone, date_of_birth, ban state) are never included —
/// use `/api/user/me` for the authenticated user's own full record.
pub async fn get_user_profile(
    State(state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
) -> Result<Json<db::users::PublicProfile>, ApiError> {
    let profile = db::users::find_public_profile(&state.db, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    println!("profile: {:?}", profile);
    Ok(Json(profile))
}
