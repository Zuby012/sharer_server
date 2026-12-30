use crate::{
    auth_middleware::AuthUser,
    db,
    error::ApiError,
    extractors::{AppJson, AppPath},
    state::AppState,
};
use axum::{Extension, Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Deserialize)]
pub struct RegisterDeviceRequest {
    device_id: Uuid,
    public_key: String,
    name: Option<String>,
}

#[derive(Serialize)]
pub struct RegisterDeviceResponse {
    device_id: Uuid,
    name: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn register_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppJson(body): AppJson<RegisterDeviceRequest>,
) -> Result<Json<RegisterDeviceResponse>, ApiError> {
    let key = body.public_key.trim();
    if key.is_empty() || key.len() > 4096 {
        return Err(ApiError::BadRequest("invalid public key".to_string()));
    }

    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.chars().count() > 100 {
                s.chars().take(100).collect()
            } else {
                s.to_string()
            }
        })
        .unwrap_or_else(|| "Device".to_string());

    match db::devices::register_or_update(
        &state.db,
        auth.user_id,
        body.device_id,
        key,
        Some(&name),
    )
    .await?
    {
        Some(r) => {
            tracing::info!(
                "device {} registered for user {}",
                r.device_id,
                auth.user_id
            );
            Ok(Json(RegisterDeviceResponse {
                device_id: r.device_id,
                name: r.name,
                created_at: r.created_at,
            }))
        }
        None => Err(ApiError::Forbidden(
            "device belongs to another user".to_string(),
        )),
    }
}

#[derive(Serialize)]
pub struct ListDevicesResponse {
    devices: Vec<db::devices::DeviceSummary>,
}

pub async fn list_devices(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
) -> Result<Json<ListDevicesResponse>, ApiError> {
    let devices = db::devices::list_active(&state.db, auth.user_id).await?;
    Ok(Json(ListDevicesResponse { devices }))
}

pub async fn revoke_device(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppPath(device_id): AppPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    match db::devices::revoke(&state.db, auth.user_id, device_id).await? {
        db::devices::RevokeResult::Revoked => {
            // Notify all of this user's devices (including the one being revoked,
            // so it can wipe and log out immediately).
            if let Some(io) = state.io.get() {
                let payload = serde_json::json!({ "device_id": device_id.to_string() });
                let _ = io
                    .to(auth.user_id.to_string())
                    .emit("device:revoked", &payload)
                    .await;
            }
            tracing::info!("device {} revoked by user {}", device_id, auth.user_id);
            Ok(StatusCode::NO_CONTENT)
        }
        db::devices::RevokeResult::AlreadyRevoked => Ok(StatusCode::NO_CONTENT),
        db::devices::RevokeResult::NotFound => Err(ApiError::NotFound),
        db::devices::RevokeResult::NotYours => {
            Err(ApiError::Forbidden("not your device".to_string()))
        }
    }
}

#[derive(Serialize)]
pub struct UserKeysResponse {
    devices: Vec<db::devices::DeviceKeyEntry>,
}

pub async fn user_keys(
    State(state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
    AppPath(user_id): AppPath<Uuid>,
) -> Result<Json<UserKeysResponse>, ApiError> {
    match db::devices::keys_for_user(&state.db, user_id).await? {
        Some(devices) => Ok(Json(UserKeysResponse { devices })),
        None => Err(ApiError::NotFound),
    }
}

#[derive(Deserialize)]
pub struct BulkKeysRequest {
    user_ids: Vec<Uuid>,
}

#[derive(Serialize)]
pub struct BulkKeysResponse {
    keys: HashMap<Uuid, Vec<db::devices::DeviceKeyEntry>>,
}

pub async fn bulk_keys(
    State(state): State<AppState>,
    Extension(_auth): Extension<AuthUser>,
    AppJson(body): AppJson<BulkKeysRequest>,
) -> Result<Json<BulkKeysResponse>, ApiError> {
    if body.user_ids.len() > 100 {
        return Err(ApiError::BadRequest(
            "too many user_ids (max 100)".to_string(),
        ));
    }
    let keys = db::devices::bulk_keys_for_users(&state.db, &body.user_ids).await?;
    Ok(Json(BulkKeysResponse { keys }))
}