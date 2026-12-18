use crate::{auth_middleware::AuthUser, db, error::ApiError, extractors::AppPath, state::AppState};
use axum::{Extension, Json, extract::State};
use serde::Serialize;
use uuid::Uuid;

#[derive(Serialize)]
pub struct FollowResponse {
    pub is_following: bool,
    pub followers_count: i64,
}

/// POST /api/follow/{user_id}
/// Idempotent: already-followed returns the same 200 as a fresh follow.
pub async fn follow_user(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
) -> Result<Json<FollowResponse>, ApiError> {
    if user_id == auth.user_id {
        return Err(ApiError::BadRequest("cannot follow yourself".to_string()));
    }

    // Target must exist and be active (not deleted, not banned).
    if db::users::find_public_profile(&state.db, user_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }

    let created_at_opt = db::follows::follow(&state.db, auth.user_id, user_id).await?;

    let followers_count = db::follows::followers_count(&state.db, user_id).await?;

    if created_at_opt.is_some() {
        tracing::info!(
            "user {} followed user {} (followers now {})",
            auth.user_id,
            user_id,
            followers_count
        );
    }

    Ok(Json(FollowResponse {
        is_following: true,
        followers_count,
    }))
}

/// DELETE /api/follow/{user_id}
/// Idempotent: unfollowing something you weren't following is still a 200.
pub async fn unfollow_user(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
) -> Result<Json<FollowResponse>, ApiError> {
    if user_id == auth.user_id {
        return Err(ApiError::BadRequest("cannot follow yourself".to_string()));
    }

    if db::users::find_public_profile(&state.db, user_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }

    let removed = db::follows::unfollow(&state.db, auth.user_id, user_id).await?;
    let followers_count = db::follows::followers_count(&state.db, user_id).await?;

    if removed > 0 {
        tracing::info!(
            "user {} unfollowed user {} (followers now {})",
            auth.user_id,
            user_id,
            followers_count
        );
    }

    Ok(Json(FollowResponse {
        is_following: false,
        followers_count,
    }))
}
