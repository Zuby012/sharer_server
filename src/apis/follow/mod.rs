mod handlers;

use crate::state::AppState;
use axum::{
    Router,
    routing::{delete, post},
};

pub fn router() -> Router<AppState> {
    Router::new().route(
        "/{user_id}",
        post(handlers::follow_user).delete(handlers::unfollow_user),
    )
}
