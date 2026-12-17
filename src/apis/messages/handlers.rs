use crate::{
    auth_middleware::AuthUser, db, db::message_status::OutgoingStatus, error::ApiError,
    extractors::AppQuery, socket::IncomingMessage, state::AppState,
};
use axum::{Extension, Json, extract::State};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct SyncQuery {
    /// ISO 8601 timestamp. Omit to fetch the last 30 days (the retention window).
    since: Option<String>,
}

#[derive(Serialize)]
pub struct SyncResponse {
    pub messages: Vec<IncomingMessage>,
    pub status_updates: Vec<OutgoingStatus>,
}

/// GET /api/messages?since=…
///
/// Returns every message addressed to the caller after `since`, oldest
/// first. The client writes these into SQLocal and dedups by `id`.
pub async fn sync_messages(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppQuery(params): AppQuery<SyncQuery>,
) -> Result<Json<SyncResponse>, ApiError> {
    let since = match params.since.as_deref() {
        Some(s) => DateTime::parse_from_rfc3339(s)
            .map_err(|_| ApiError::BadRequest("invalid 'since' timestamp".to_string()))?
            .with_timezone(&Utc),
        None => Utc::now() - Duration::days(30),
    };

    let messages = db::messages::fetch_since(&state.db, auth.user_id, since).await?;
    let status_updates =
        db::message_status::fetch_outgoing_status_since(&state.db, auth.user_id, since).await?;

    tracing::info!(
        "user {} synced {} message(s) and {} status update(s)",
        auth.user_id,
        messages.len(),
        status_updates.len(),
    );

    Ok(Json(SyncResponse {
        messages,
        status_updates,
    }))
}
