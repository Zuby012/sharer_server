//! Periodic cleanup of data that has outlived its usefulness.
//!
//! Runs once at startup and then once an hour. All three deletes are
//! idempotent and safe to run in any environment — running them a bit
//! late never causes a correctness problem, only a little extra storage.
//!
//! Windows are deliberately generous, so nothing needed for security
//! (replay detection, rate-limit history) is removed while it could
//! still matter:
//!   - sessions:      expired, or revoked, more than 7 days ago
//!   - verifications: expired more than 24 hours ago
//!   - users:         soft-deleted more than 30 days ago
//!
//! Deleting a user cascades to their accounts and sessions
//! (ON DELETE CASCADE on those foreign keys). Verifications are keyed
//! by email, not user_id, so they are cleaned up on their own schedule.

use sqlx::PgPool;
use std::time::Duration;

const RUN_EVERY_SECS: u64 = 60 * 60; // one hour

pub async fn run(pool: PgPool) {
    let mut ticker = tokio::time::interval(Duration::from_secs(RUN_EVERY_SECS));
    loop {
        ticker.tick().await; // first tick is immediate, so this also runs at startup
        match run_once(&pool).await {
            Ok(stats) => {
                if stats.any() {
                    tracing::info!(
                        "purge: {} sessions, {} verifications, {} users deleted",
                        stats.sessions,
                        stats.verifications,
                        stats.users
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
    messages: u64,
}

impl PurgeStats {
    fn any(&self) -> bool {
        self.sessions > 0 || self.verifications > 0 || self.users > 0 || self.messages > 0
    }
}

async fn run_once(pool: &PgPool) -> Result<PurgeStats, sqlx::Error> {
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

    let messages = sqlx::query!("DELETE FROM messages WHERE expires_at < now()")
        .execute(pool)
        .await?
        .rows_affected();

    let _ = sqlx::query!("DELETE FROM message_status WHERE expires_at < now()")
        .execute(pool)
        .await?;

    Ok(PurgeStats {
        sessions,
        verifications,
        users,
        messages,
    })
}
