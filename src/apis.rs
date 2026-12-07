mod auths;
mod health;
mod otp;
mod user;

use crate::{auth_middleware::require_auth, state::AppState};
use axum::{Router, middleware};

pub fn router(state: AppState) -> Router<AppState> {
    let protected = Router::new()
        .nest("/v1", user::router())
        .route_layer(middleware::from_fn_with_state(state, require_auth));

    Router::new()
        .nest("/api/auth", auths::router())
        .merge(health::router())
        .nest("/api/otp", otp::router())
        .merge(protected)
}
