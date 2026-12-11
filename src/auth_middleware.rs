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
    http::{HeaderMap, header::AUTHORIZATION},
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
    // ---- 1. the access token must be present and correctly signed ----
    let token = bearer_token(req.headers()).ok_or_else(|| unauthorized("missing access token"))?;
    let claims = tokens::decode_access_token(&state.jwt_secret, token)
        .map_err(|_| unauthorized("invalid access token"))?;

    // ---- 2. expired: the client must renew it through /api/auth/access-token ----
    if claims.exp <= Utc::now().timestamp() {
        return Err(unauthorized("access token expired"));
    }

    // ---- 3. the session must still be active (one cheap indexed query) ----
    // A database error returns 500 on purpose: failing closed is safer than
    // letting a possibly revoked session through.
    if !db::sessions::is_active(&state.db, claims.sid, claims.sub).await? {
        return Err(unauthorized("session is no longer active"));
    }

    // ---- 4. let the request through as this user ----
    req.extensions_mut().insert(AuthUser {
        user_id: claims.sub,
        session_id: claims.sid,
    });
    Ok(next.run(req).await)
}
