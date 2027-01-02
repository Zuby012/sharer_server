use crate::{auth_middleware::AuthUser, db, error::ApiError, state::AppState, tokens};
use axum::{
    Json,
    extract::{FromRequest, FromRequestParts, Path, Query},
    http::{header, request::Parts},
};
use chrono::Utc;

#[derive(FromRequest)]
#[from_request(via(Json), rejection(ApiError))]
pub struct AppJson<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(Path), rejection(ApiError))]
pub struct AppPath<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(Query), rejection(ApiError))]
pub struct AppQuery<T>(pub T);

/// Optional authentication. Extracts the caller if a valid
/// `Authorization: Bearer <token>` header is present, otherwise returns
/// `OptionalAuth(None)`. Never returns 401 — an absent, malformed, invalid,
/// expired, or revoked token is all treated as "anonymous caller".
///
/// Used by endpoints that want the caller's identity for per-user rules
/// (like "you can reclaim your own previous username") but must still
/// work when called anonymously. Does NOT enforce `X-Device-Id` — unlike
/// `require_auth`, this is a soft check only.
#[derive(Clone, Copy, Debug)]
pub struct OptionalAuth(pub Option<AuthUser>);

impl axum::extract::FromRequestParts<AppState> for OptionalAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(header_value) = parts.headers.get(header::AUTHORIZATION) else {
            return Ok(OptionalAuth(None));
        };
        let Some(token) = header_value
            .to_str()
            .ok()
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return Ok(OptionalAuth(None));
        };

        let Ok(claims) = tokens::decode_access_token(&state.jwt_secret, token) else {
            return Ok(OptionalAuth(None));
        };
        if claims.exp <= Utc::now().timestamp() {
            return Ok(OptionalAuth(None));
        }
        let active = db::sessions::is_active(&state.db, claims.sid, claims.sub).await?;
        if !active {
            return Ok(OptionalAuth(None));
        }

        Ok(OptionalAuth(Some(AuthUser {
            user_id: claims.sub,
            session_id: claims.sid,
            device_id: None,
        })))
    }
}
