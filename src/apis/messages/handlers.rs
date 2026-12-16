use crate::{
    auth_middleware::AuthUser, db, error::ApiError, extractors::AppQuery, state::AppState,
};
use axum::{Extension, Json, extract::State};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;

use crate::socket::IncomingMessage;

#[derive(Deserialize)]
pub struct SyncQuery {
    /// ISO 8601 timestamp. Omit to fetch the last 30 days (the retention window).
    since: Option<String>,
}

/// GET /api/messages?since=…
///
/// Returns every message addressed to the caller after `since`, oldest
/// first. The client writes these into SQLocal and dedups by `id`.
pub async fn sync_messages(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppQuery(params): AppQuery<SyncQuery>,
) -> Result<Json<Vec<IncomingMessage>>, ApiError> {
    let since = match params.since.as_deref() {
        Some(s) => DateTime::parse_from_rfc3339(s)
            .map_err(|_| ApiError::BadRequest("invalid 'since' timestamp".to_string()))?
            .with_timezone(&Utc),
        None => Utc::now() - Duration::days(30),
    };

    let messages = db::messages::fetch_since(&state.db, auth.user_id, since).await?;

    tracing::info!(
        "user {} synced {} message(s) since {}",
        auth.user_id,
        messages.len(),
        since.to_rfc3339(),
    );

    Ok(Json(messages))
}
