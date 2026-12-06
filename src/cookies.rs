//! Builds Set-Cookie header values for the refresh token.
//! SameSite     -> Strict: not sent on requests started from other sites
use axum::http::{header::COOKIE, HeaderMap};

pub const REFRESH_COOKIE_NAME: &str = "refresh_token";

/// Set-Cookie value that stores the refresh token for `max_age_secs` seconds.
/// The token is lowercase hex, so it needs no escaping.
pub fn refresh_cookie(token: &str, max_age_secs: i64) -> String {
    format!(
        "{REFRESH_COOKIE_NAME}={token}; HttpOnly; Secure; SameSite=Strict; Path=/api; Max-Age={max_age_secs}"
    )
}

pub fn read_refresh_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == REFRESH_COOKIE_NAME && !value.is_empty()).then(|| value.to_string())
        })
}

/// Set-Cookie value that deletes the cookie (use on logout).
pub fn clear_refresh_cookie() -> String {
    format!("{REFRESH_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Strict; Path=/api; Max-Age=0")
}
