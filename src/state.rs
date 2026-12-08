use axum_limit::MemoryBackend;
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt_secret: String,
    pub rate_limits: MemoryBackend,
}

impl AppState {
    pub async fn new() -> Self {
        let jwt_secret = std::env::var("JWT_SECRET").expect("JWT_SECRET must be set");
        assert!(
            jwt_secret.len() >= 32,
            "JWT_SECRET must be at least 32 characters"
        );

        Self {
            db: crate::db::connect().await,
            jwt_secret,
            rate_limits: MemoryBackend::default(),
        }
    }
}
