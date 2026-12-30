//! For every protected route:
//!   1. the access token (JWT) must be present and correctly signed
//!   2. it must not have expired (if it has, the client renews it through
//!      /api/auth/access-token, which checks the refresh token)
//!   3. its session must STILL be active in the database: not revoked, not
//!      expired, user not deleted or banned. This is what makes logout and
//!      bans take effect immediately, not after the token's 15 minutes.
//!
//! The two 401 messages differ on purpose so clients can react correctly:
//!   "access token expired"          -> call /api/auth/access-token and retry
//!   "session is no longer active"   -> do NOT retry, send the user to login

use crate::{db, error::ApiError, state::AppState, tokens};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, header::AUTHORIZATION},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use uuid::Uuid;

/// The logged-in user. Handlers read it with `Extension<AuthUser>`.
#[derive(Clone, Copy, Debug)]
pub struct AuthUser {
    pub user_id: Uuid,
    pub session_id: Uuid,
    /// Set by `require_auth`. `None` only in the `POST /api/devices`
    /// register path (bootstrapping).
    pub device_id: Option<Uuid>,
}

fn unauthorized(message: &str) -> ApiError {
    ApiError::Unauthorized(message.to_string())
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    // ---- 1. access token ----
    let token = bearer_token(req.headers()).ok_or_else(|| unauthorized("missing access token"))?;
    let claims = tokens::decode_access_token(&state.jwt_secret, token)
        .map_err(|_| unauthorized("invalid access token"))?;

    if claims.exp <= Utc::now().timestamp() {
        return Err(unauthorized("access token expired"));
    }

    // ---- 2. session still active ----
    if !db::sessions::is_active(&state.db, claims.sid, claims.sub).await? {
        return Err(unauthorized("session is no longer active"));
    }

    // ---- 3. device check (skipped for POST /api/devices) ----
    // The register endpoint has to be reachable before the client has a
    // device registered — the device_id is in the request body, not the
    // header. Path+method is the cleanest discriminator.
    let is_register = req.method() == Method::POST
        && req.uri().path().trim_end_matches('/') == "/api/devices";

    let device_id = if is_register {
        None
    } else {
        let header = req
            .headers()
            .get("x-device-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| unauthorized("missing x-device-id header"))?;

        let id = Uuid::parse_str(header)
            .map_err(|_| unauthorized("invalid x-device-id header"))?;

        // "not found" and "revoked" both return 401 with the same message
        // so a caller cannot enumerate device ids.
        if !db::devices::is_active_device(&state.db, id, claims.sub).await? {
            return Err(ApiError::Unauthorized("device revoked".to_string()));
        }

        Some(id)
    };

    // ---- 4. let the request through ----
    req.extensions_mut().insert(AuthUser {
        user_id: claims.sub,
        session_id: claims.sid,
        device_id,
    });
    Ok(next.run(req).await)
}