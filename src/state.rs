use crate::{email::Mailer, oauth::OAuthClients, username_bloom::UsernameBloom};
use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
use axum_limit::MemoryBackend;
use rand_core::OsRng;
use socketioxide::SocketIo;
use sqlx::PgPool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct PendingVoiceNote {
    pub id: String,
    pub sender_id: Uuid,
    pub sender_name: String,
    pub sender_image: Option<String>,
    pub mime: String,
    pub duration_ms: u32,
    pub data: Vec<u8>,
    pub created_at: String,
}

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt_secret: String,
    pub rate_limits: MemoryBackend,
    pub dummy_hash: String,
    pub oauth: OAuthClients,
    pub username_bloom: Arc<UsernameBloom>,
    pub mailer: Mailer,
    pub http_client: reqwest::Client,
    pub online_users: Arc<Mutex<HashMap<Uuid, usize>>>,
    pub pending_offline: Arc<Mutex<HashMap<Uuid, u64>>>,
    /// Monotonic counter for grace-timer generations.
    pub presence_gen: Arc<AtomicU64>,

    /// Set in `main` after building the socket layer. Emits from HTTP
    /// handlers and the grace-timer task read it via `.get()`.
    pub io: Arc<OnceLock<SocketIo>>,
    pub pending_voice_notes: Arc<Mutex<HashMap<Uuid, Vec<PendingVoiceNote>>>>,
    pub voice_note_senders: Arc<Mutex<HashMap<String, (Uuid, Instant)>>>,
}

impl AppState {
    pub async fn new() -> Self {
        let db = crate::db::connect().await;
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

        // Bloom filter for the check-username fast path.
        let username_bloom = Arc::new(UsernameBloom::new());
        match crate::db::users::all_active_usernames(&db).await {
            Ok(usernames) => {
                for u in &usernames {
                    username_bloom.insert(u);
                }
                // Also populate from history — these usernames are permanently
                // reserved, so they belong in the "definitely taken" set.
                match crate::db::users::all_previous_usernames(&db).await {
                    Ok(prev) => {
                        for p in &prev {
                            username_bloom.insert(p);
                        }
                        username_bloom.mark_populated();
                        tracing::info!(
                            "username bloom populated: {} current + {} historical entries",
                            usernames.len(),
                            prev.len()
                        );
                    }
                    Err(e) => {
                        tracing::error!(
                            "failed to load previous usernames into bloom filter: {e} \
                            (history reclaim will still work, just slower — DB query per check)"
                        );
                        // Leave filter unpopulated so check-username always
                        // falls through to the DB — safe.
                    }
                }
            }
            Err(e) => {
                tracing::error!(
                    "failed to populate username bloom filter: {e} \
                    (check-username will fall back to the DB)"
                );
            }
        }

        Self {
            db,
            jwt_secret,
            rate_limits: MemoryBackend::default(),
            dummy_hash,
            oauth: OAuthClients::from_env(),
            username_bloom,
            mailer: Mailer::from_env(),
            online_users: Arc::new(Mutex::new(HashMap::new())),
            pending_offline: Arc::new(Mutex::new(HashMap::new())),
            presence_gen: Arc::new(AtomicU64::new(0)),
            io: Arc::new(OnceLock::new()),
            http_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .expect("could not build HTTP client"),
            pending_voice_notes: Arc::new(Mutex::new(HashMap::new())),
            voice_note_senders: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn is_user_online(&self, user_id: Uuid) -> bool {
        self.online_users
            .lock()
            .unwrap()
            .get(&user_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Registers a new connection. Returns true if this is a fresh
    /// offline → online transition that subscribers should be told about
    /// (i.e., the user was not already online on another device and was
    /// not in the grace period).
    pub fn user_connected(&self, user_id: Uuid) -> bool {
        let mut counts = self.online_users.lock().unwrap();
        let count = counts.entry(user_id).or_insert(0);
        let was_offline = *count == 0;
        *count += 1;
        drop(counts);

        if !was_offline {
            return false; // another device is already online, no broadcast
        }

        let was_in_grace = self
            .pending_offline
            .lock()
            .unwrap()
            .remove(&user_id)
            .is_some();
        // Broadcast only if not in grace — during grace, subscribers still
        // see the user as online.
        !was_in_grace
    }

    /// Registers a disconnect. Returns Some(gen) if the caller should
    /// schedule a grace timer; None if another device is still connected
    /// (no action needed).
    pub fn user_disconnected(&self, user_id: Uuid) -> Option<u64> {
        let mut counts = self.online_users.lock().unwrap();
        let became_offline = if let Some(count) = counts.get_mut(&user_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&user_id);
                true
            } else {
                false
            }
        } else {
            false
        };
        drop(counts);

        if !became_offline {
            return None;
        }

        let generation = self.presence_gen.fetch_add(1, Ordering::SeqCst);
        self.pending_offline
            .lock()
            .unwrap()
            .insert(user_id, generation);
        Some(generation)
    }

    /// Called by the grace timer when it fires. Returns true if the offline
    /// broadcast should proceed: the timer is still valid (no reconnect
    /// happened) and the user is still disconnected.
    pub fn complete_grace(&self, user_id: Uuid, generation: u64) -> bool {
        let mut pending = self.pending_offline.lock().unwrap();
        if pending.get(&user_id).copied() != Some(generation) {
            return false; // superseded or cancelled by reconnect
        }
        pending.remove(&user_id);

        let count = self
            .online_users
            .lock()
            .unwrap()
            .get(&user_id)
            .copied()
            .unwrap_or(0);
        count == 0
    }

    /// True if subscribers should see this user as online right now —
    /// either because a socket is open, or because they are in the grace
    /// period after a disconnect. Used by the subscribe snapshot.
    pub fn is_visible_online(&self, user_id: Uuid) -> bool {
        let count = self
            .online_users
            .lock()
            .unwrap()
            .get(&user_id)
            .copied()
            .unwrap_or(0);
        if count > 0 {
            return true;
        }
        self.pending_offline.lock().unwrap().contains_key(&user_id)
    }

    /// Explicit logout. Cancels any pending grace and returns true if the
    /// caller should broadcast `online: false` immediately.
    pub fn user_explicitly_offline(&self, user_id: Uuid) -> bool {
        let was_in_grace = self
            .pending_offline
            .lock()
            .unwrap()
            .remove(&user_id)
            .is_some();
        let currently_online = self
            .online_users
            .lock()
            .unwrap()
            .get(&user_id)
            .copied()
            .unwrap_or(0)
            > 0;
        was_in_grace || currently_online
    }

    // is_user_online — keep the existing method unchanged. It must still
    // mean "at least one socket is open" (not "visible online") because the
    // offline-message logic in `on_message_send` uses it: during the grace
    // period the socket is closed, so messages sent to the user MUST be
    // stored for offline delivery even though presence subscribers still
    // see them as online.
}
