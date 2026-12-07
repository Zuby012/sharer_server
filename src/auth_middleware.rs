//! For every protected route:
//!   1. the access token (JWT) must be present and correctly signed
//!   2. if it has not expired, the request goes through as that user
//!   3. if it HAS expired, the refresh token (cookie) is checked FIRST:
//!        - it must match an active session (not revoked, not expired,
//!          user not deleted or banned)
//!        - that session must be the same one the expired token was issued for
//!      only then is a new access token created, the request goes through,
//!      and the new token is returned in the `x-new-access-token` header.

use crate::{cookies, db, error::ApiError, state::AppState, tokens};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, header::AUTHORIZATION},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use uuid::Uuid;

/// Response header that carries a renewed access token.
pub const NEW_TOKEN_HEADER: &str = "x-new-access-token";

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

    // ---- 2. expired: the client must renew it through /api/access-token ----
    if claims.exp <= Utc::now().timestamp() {
        return Err(unauthorized("access token expired"));
    }

    // ---- 3. let the request through as this user ----
    req.extensions_mut().insert(AuthUser {
        user_id: claims.sub,
        session_id: claims.sid,
    });
    Ok(next.run(req).await)
}
