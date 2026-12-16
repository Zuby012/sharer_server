use crate::email::Mailer;
use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
use axum_limit::MemoryBackend;
use rand_core::OsRng;
use sqlx::PgPool;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt_secret: String,
    pub rate_limits: MemoryBackend,
    pub dummy_hash: String,
    pub mailer: Mailer,
    /// How many live sockets each user currently has open.
    /// 0 sockets = offline; >0 = online on at least one device.
    /// Keyed by user id so multiple devices multiply the count.
    pub online_users: Arc<Mutex<HashMap<Uuid, usize>>>,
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
            online_users: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Called from `on_connect` once the token is verified.
    pub fn user_connected(&self, user_id: Uuid) {
        *self
            .online_users
            .lock()
            .unwrap()
            .entry(user_id)
            .or_insert(0) += 1;
    }

    /// Called from `on_disconnect`. Saturates at 0 so a double-fire or
    /// out-of-order call never underflows.
    pub fn user_disconnected(&self, user_id: Uuid) {
        let mut map = self.online_users.lock().unwrap();
        if let Some(count) = map.get_mut(&user_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&user_id);
            }
        }
    }

    /// True if the user has at least one open socket right now.
    pub fn is_user_online(&self, user_id: Uuid) -> bool {
        self.online_users
            .lock()
            .unwrap()
            .get(&user_id)
            .map(|c| *c > 0)
            .unwrap_or(false)
    }
}
