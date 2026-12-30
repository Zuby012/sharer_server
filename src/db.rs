use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;

pub mod accounts;
pub mod devices;
pub mod follows;
pub mod groups;
pub mod message_status;
pub mod messages;
pub mod sessions;
pub mod users;
pub mod verifications;

pub async fn connect() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");

    let pool = PgPoolOptions::new()
        .min_connections(5) // keep at least 5 open
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(30)) // Neon may be waking up
        .connect(&url)
        .await
        .expect("failed to connect to the database");

    sqlx::migrate!()
        .run(&pool)
        .await
        .expect("migrations failed");
    pool
}
