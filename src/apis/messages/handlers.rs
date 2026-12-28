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
/// first. The client writes these into IndexDB and dedups by `id`.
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

    // ---- delete what was just returned ----
    //
    // Best-effort: a delete failure must not fail the request — the
    // client already has the data from the SELECT above, and the next
    // sync will simply re-return the messages. SQLocal dedups on insert,
    // so re-delivery is safe.
    let message_ids: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
    let deleted_messages =
        match db::messages::delete_delivered(&state.db, &message_ids, auth.user_id).await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!(
                    "sync: delete_delivered failed for user {}: {e}",
                    auth.user_id
                );
                0
            }
        };

    // Only `viewed` is terminal and safe to delete. `sent` and
    // `delivered` rows must stay so later acks can still update them.
    let viewed_ids: Vec<String> = status_updates
        .iter()
        .filter(|u| u.status == "viewed")
        .map(|u| u.id.clone())
        .collect();
    let deleted_statuses =
        match db::message_status::delete_viewed(&state.db, &viewed_ids, auth.user_id).await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("sync: delete_viewed failed for user {}: {e}", auth.user_id);
                0
            }
        };

    tracing::info!(
        "user {} synced {} message(s) ({} deleted) and {} status update(s) ({} terminal deleted)",
        auth.user_id,
        messages.len(),
        deleted_messages,
        status_updates.len(),
        deleted_statuses,
    );

    Ok(Json(SyncResponse {
        messages,
        status_updates,
    }))
}
