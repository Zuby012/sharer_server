mod apis;
mod auth_middleware;
mod cookies;
mod db;
mod error;
mod extractors;
mod rate_limit;
mod state;
mod tokens;
mod validation;

use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt::init();

    let state = state::AppState::new().await;
    let app = apis::router(state.clone()).with_state(state);

    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    tracing::info!("Sharer server listening on port 8080");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}
