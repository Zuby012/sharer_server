mod handlers;

use crate::state::AppState;
use axum::{Router, routing::get};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/me", get(handlers::get_me))
        .route("/search/users", get(handlers::search_users))
        .route("/{id}", get(handlers::get_user_profile))
}
