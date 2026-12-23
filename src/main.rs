mod apis;
mod auth_middleware;
mod cookies;
mod db;
mod email;
mod error;
mod extractors;
mod otp_code;
mod purge;
mod rate_limit;
mod socket;
mod state;
mod tokens;
mod validation;

use axum::{http::HeaderValue, middleware};
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;

#[tokio::main]
async fn main() {
    match dotenvy::dotenv() {
        Ok(_) => {}
        Err(e) if e.not_found() => {} // no .env file, which is normal on Render
        Err(e) => panic!("your .env file could not be read: {e}"),
    }

    tracing_subscriber::fmt::init();

    let state = state::AppState::new().await;

    // Background purge of expired sessions, dead verifications and
    // long-deleted users. Runs immediately, then once an hour.
    tokio::spawn(purge::run(state.clone()));

    let (socket_layer, io) = socket::layer(state.clone());
    state.io.set(io).ok();

    // One log line per request: method, path, status, latency.
    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
        .on_response(DefaultOnResponse::new().level(Level::INFO));

    let allowed_origins: String = std::env::var("ORIGINS_URL")
        .unwrap_or_else(|_| "http://localhost:3000".to_string())
        .parse()
        .unwrap();

    let origins: Vec<HeaderValue> = allowed_origins
        .split(',')
        .map(|url| url.trim().parse::<HeaderValue>().unwrap())
        .collect();

    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = apis::router(state.clone())
        .with_state(state)
        .layer(middleware::from_fn(rate_limit::limit_response_as_json))
        .layer(trace_layer)
        .layer(socket_layer)
        .layer(cors);

    // Render (and most PaaS) inject the port to bind to.
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    tracing::info!("Kivo server listening on port {port}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}
