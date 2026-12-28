mod handlers;
use crate::state::AppState;
use axum::{
    Router,
    routing::{get, post, put},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/register", post(handlers::register_user))
        .route("/login", post(handlers::login_user))
        .route("/access-token", post(handlers::refresh_access_token))
        .route("/refresh", post(handlers::refresh_token))
        .route("/logout", post(handlers::logout_user))
        .route("/password/reset", put(handlers::reset_password))
        .route("/check-username", get(handlers::check_username))
}
