mod handlers;

use crate::state::AppState;
use axum::{
    Router,
    routing::{delete, get, post},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            get(handlers::list_devices).post(handlers::register_device),
        )
        .route("/keys", post(handlers::bulk_keys))
        .route("/{device_id}", delete(handlers::revoke_device))
        .route("/{user_id}/keys", get(handlers::user_keys))
}