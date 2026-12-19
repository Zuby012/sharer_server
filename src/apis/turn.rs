use crate::error::ApiError;
use axum::extract::State;
use serde_json::{Value, json};

use crate::state::AppState;

/// GET /api/turn-credentials
///
/// Generates short-lived Cloudflare TURN credentials for the authenticated
/// user and returns the `iceServers` array exactly as Cloudflare sent it.
/// The browser passes this straight into PeerJS:
/// `new Peer(id, { config: { iceServers } })`.
pub async fn turn_credentials(
    State(state): State<AppState>,
) -> Result<axum::Json<Value>, ApiError> {
    let key_id = std::env::var("TURN_KEY_ID")
        .map_err(|_| ApiError::Internal("TURN_KEY_ID is not set".to_string()))?;
    let api_token = std::env::var("TURN_KEY_API_TOKEN")
        .map_err(|_| ApiError::Internal("TURN_KEY_API_TOKEN is not set".to_string()))?;

    let url = format!(
        "https://rtc.live.cloudflare.com/v1/turn/keys/{key_id}/credentials/generate-ice-servers"
    );

    // Cloudflare's documented endpoint: POST with a TTL in seconds.
    // Maximum TTL is 48 hours (172800 s); 24 hours is a safe default.
    let response = state
        .http_client
        .post(&url)
        .bearer_auth(&api_token)
        .json(&json!({ "ttl": 86400 }))
        .send()
        .await
        .map_err(|e| {
            tracing::error!("Cloudflare TURN request failed: {e}");
            ApiError::Internal("could not generate TURN credentials".to_string())
        })?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        tracing::error!("Cloudflare TURN API returned {status}: {body}");
        return Err(ApiError::Internal(
            "could not generate TURN credentials".to_string(),
        ));
    }

    // Cloudflare returns 201 with { "iceServers": [ ... ] }.
    // We pass it through unchanged — the frontend uses it as-is.
    let body: Value = response.json().await.map_err(|e| {
        tracing::error!("could not parse Cloudflare TURN response: {e}");
        ApiError::Internal("invalid TURN response from Cloudflare".to_string())
    })?;

    Ok(axum::Json(body))
}
