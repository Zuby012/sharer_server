mod apis;
mod auth_middleware;
mod cookies;
mod db;
mod email;
mod error;
mod extractors;
mod otp_code;
mod rate_limit;
mod state;
mod tokens;
mod validation;

use axum::middleware;
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    match dotenvy::dotenv() {
    Ok(_) => {}
    Err(e) if e.not_found() => {} // no .env file, which is normal on Render
    Err(e) => panic!("your .env file could not be read: {e}"),
}

    tracing_subscriber::fmt::init();

    let state = state::AppState::new().await;
    let app = apis::router(state.clone())
        .with_state(state)
        .layer(middleware::from_fn(rate_limit::limit_response_as_json));

    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    tracing::info!("Sharer server listening on port 8080");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}
