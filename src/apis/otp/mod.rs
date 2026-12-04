mod handlers;

use crate::state::AppState;
use axum::{Router, routing::post};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/request", post(handlers::request_otp))
        .route("/verify", post(handlers::verify_otp))
}
