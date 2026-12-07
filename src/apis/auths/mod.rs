mod handlers;
use crate::{rate_limit::rate_limit_error, state::AppState};
use tower_governor::{GovernorLayer, governor::GovernorConfigBuilder};

use axum::{
    Router,
    routing::{post, put},
};

pub fn router() -> Router<AppState> {
    // strict: ~5 login attempts, then one more every 30 seconds
    let login_limit = GovernorConfigBuilder::default()
        .per_second(30)
        .burst_size(5)
        .finish()
        .unwrap();

    // strict: ~3 registration attempts, then one more every 12 seconds
    let register_limit = GovernorConfigBuilder::default()
        .per_second(12)
        .burst_size(5)
        .finish()
        .unwrap();

    Router::new()
        .route(
            "/register",
            post(handlers::register_user)
                .layer(GovernorLayer::new(register_limit).error_handler(rate_limit_error)),
        )
        .route(
            "/login",
            post(handlers::login_user)
                .layer(GovernorLayer::new(login_limit).error_handler(rate_limit_error)),
        )
        .route("/access-token", post(handlers::refresh_access_token))
        .route("/refresh", post(handlers::refresh_token))
        .route("/logout", post(handlers::logout_user))
        .route("/password/reset", put(handlers::reset_password))
}
