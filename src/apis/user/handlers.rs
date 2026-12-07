use crate::{auth_middleware::AuthUser, db, error::ApiError, state::AppState};
use axum::{Extension, Json, extract::State};

pub async fn get_me(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
) -> Result<Json<db::users::User>, ApiError> {
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(user))
}
