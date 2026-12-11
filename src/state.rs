use crate::email::Mailer;
use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
use axum_limit::MemoryBackend;
use rand_core::OsRng;
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt_secret: String,
    pub rate_limits: MemoryBackend,
    pub dummy_hash: String,
    pub mailer: Mailer,
}

impl AppState {
    pub async fn new() -> Self {
        let jwt_secret = std::env::var("JWT_SECRET").expect("JWT_SECRET must be set");
        assert!(
            jwt_secret.len() >= 32,
            "JWT_SECRET must be at least 32 characters"
        );

        let dummy_hash = {
            let salt = SaltString::generate(&mut OsRng);
            SaltString::generate(&mut OsRng);
            Argon2::default()
                .hash_password(b"not-a-real-password", &salt)
                .expect("could not build dummy password hash")
                .to_string()
        };

        Self {
            db: crate::db::connect().await,
            jwt_secret,
            rate_limits: MemoryBackend::default(),
            dummy_hash,
            mailer: Mailer::from_env(),
        }
    }
}
