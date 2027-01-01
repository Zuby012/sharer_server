mod handlers;

use crate::state::AppState;
use axum::{
    Router,
    routing::{get, put},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/me", get(handlers::get_me).patch(handlers::patch_me))
        .route("/me/public-key", put(handlers::set_public_key))
        .route("/search/users", get(handlers::search_users))
        .route("/{id}", get(handlers::get_user_profile))
        .route("/{id}/public-key", get(handlers::get_public_key))
        .route("/{id}/followers", get(handlers::list_followers))
        .route("/{id}/following", get(handlers::list_following))
}
