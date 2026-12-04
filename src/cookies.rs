//! Builds Set-Cookie header values for the refresh token.
//! SameSite     -> Strict: not sent on requests started from other sites

pub const REFRESH_COOKIE_NAME: &str = "refresh_token";

/// Set-Cookie value that stores the refresh token for `max_age_secs` seconds.
/// The token is lowercase hex, so it needs no escaping.
pub fn refresh_cookie(token: &str, max_age_secs: i64) -> String {
    format!(
        "{REFRESH_COOKIE_NAME}={token}; HttpOnly; Secure; SameSite=Strict; Path=/auth; Max-Age={max_age_secs}"
    )
}

/// Set-Cookie value that deletes the cookie (use on logout).
pub fn clear_refresh_cookie() -> String {
    format!("{REFRESH_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Strict; Path=/auth; Max-Age=0")
}
