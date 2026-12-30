mod auths;
mod devices;
mod follow;
mod health;
mod messages;
mod otp;
mod turn;
mod user;

use crate::{auth_middleware::require_auth, oauth, state::AppState};
use axum::{Router, middleware};

pub fn router(state: AppState) -> Router<AppState> {
    let protected = Router::new()
        .nest("/api/user", user::router())
        .nest("/api/otp", otp::router())
        .nest("/api/messages", messages::router())
        .nest("/api/follow", follow::router())
        .nest("/api/devices", devices::router())
        .route(
            "/api/turn-credentials",
            axum::routing::get(turn::turn_credentials),
        )
        .route_layer(middleware::from_fn_with_state(state, require_auth));

    Router::new()
        .nest("/api/auth", auths::router())
        .nest("/api/auth/oauth", oauth::router())
        .merge(health::router())
        .merge(protected)
}
