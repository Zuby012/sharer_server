//! Periodic cleanup of data that has outlived its usefulness.
//!
//! Runs once at startup and then once an hour. All the DB deletes are
//! idempotent and safe to run in any environment. In-memory cleanup
//! (voice-note routing entries) also runs on the same cadence.
//!
//! Windows are deliberately generous, so nothing needed for security
//! (replay detection, rate-limit history) is removed while it could
//! still matter:
//!   - sessions:      expired, or revoked, more than 7 days ago
//!   - verifications: expired more than 24 hours ago
//!   - users:         soft-deleted more than 30 days ago
//!   - voice routing: 24 hours (sender-id map entries for notes that
//!                    were never delivered/viewed)

use crate::state::AppState;
use std::time::{Duration, Instant};

const RUN_EVERY_SECS: u64 = 60 * 60; // one hour

pub async fn run(state: AppState) {
    let mut ticker = tokio::time::interval(Duration::from_secs(RUN_EVERY_SECS));
    loop {
        ticker.tick().await; // first tick immediate — runs at startup
        match run_once(&state).await {
            Ok(stats) => {
                if stats.any() {
                    tracing::info!(
                        "purge: {} sessions, {} verifications, {} users, {} voice-routing entries removed",
                        stats.sessions,
                        stats.verifications,
                        stats.users,
                        stats.voice_routing,
                    );
                }
            }
            Err(e) => tracing::error!("purge job failed: {e}"),
        }
    }
}

#[derive(Default)]
struct PurgeStats {
    sessions: u64,
    verifications: u64,
    users: u64,
    voice_routing: u64,
}

impl PurgeStats {
    fn any(&self) -> bool {
        self.sessions > 0 || self.verifications > 0 || self.users > 0 || self.voice_routing > 0
    }
}

async fn run_once(state: &AppState) -> Result<PurgeStats, sqlx::Error> {
    let pool = &state.db;

    let sessions = sqlx::query!(
        r#"DELETE FROM sessions
           WHERE (expires_at < now() - interval '7 days')
              OR (revoked_at < now() - interval '7 days')"#
    )
    .execute(pool)
    .await?
    .rows_affected();

    let verifications = sqlx::query!(
        r#"DELETE FROM verifications
           WHERE expires_at < now() - interval '24 hours'"#
    )
    .execute(pool)
    .await?
    .rows_affected();

    let users = sqlx::query!(
        r#"DELETE FROM users
           WHERE deleted_at < now() - interval '30 days'"#
    )
    .execute(pool)
    .await?
    .rows_affected();

    // Voice-note routing entries: 24h TTL. These are notes the recipient
    // never acknowledged (viewed), so the sender's dot stays at
    // "delivered" forever otherwise. Text messages do not need this —
    // their status is DB-backed and does not expire here.
    const VOICE_ROUTING_TTL_SECS: u64 = 24 * 60 * 60;
    let voice_routing = {
        let mut map = state.voice_note_senders.lock().unwrap();
        let now = Instant::now();
        let before = map.len();
        map.retain(|_, (_, inserted_at)| {
            now.duration_since(*inserted_at).as_secs() < VOICE_ROUTING_TTL_SECS
        });
        (before - map.len()) as u64
    };

    Ok(PurgeStats {
        sessions,
        verifications,
        users,
        voice_routing,
    })
}
