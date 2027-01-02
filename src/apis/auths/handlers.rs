use crate::{
    cookies, db,
    error::ApiError,
    extractors::{AppJson, AppQuery, OptionalAuth},
    rate_limit::{
        CheckUsernameLimit, LoginLimit, LogoutLimit, OptionalClientIp, RefreshLimit, RegisterLimit,
    },
    state::AppState,
    tokens, validation,
};
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use axum::{
    Json,
    extract::State,
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{SET_COOKIE, USER_AGENT},
    },
    response::{IntoResponse, Response},
};
use chrono::{Duration, NaiveDate, Utc};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
pub struct RegisterRequest {
    // required
    username: String,
    password: String,
    // at least one of these two is required
    email: Option<String>,
    phone: Option<String>,
    // optional
    first_name: Option<String>,
    last_name: Option<String>,
    nickname: Option<String>,
    date_of_birth: Option<NaiveDate>,
}

// turns "" or "   " into None so empty strings never hit the UNIQUE columns
fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

//######################################################################################################################
///Users registration handler.
pub async fn register_user(
    State(state): State<AppState>,           // extract the shared state
    _limit: RegisterLimit,                   // extract the rate limit
    AppJson(body): AppJson<RegisterRequest>, // extract the JSON body
) -> Result<(StatusCode, Json<db::users::User>), ApiError> {
    // ---- clean + validate (all the rules live in validation.rs) ----
    let username = validation::username(&body.username)?;
    validation::password(&body.password)?;

    // `clean` turns "" into None; `.transpose()?` validates the value only if present
    let email = clean(body.email)
        .map(|e| validation::email(&e))
        .transpose()?;
    let phone = clean(body.phone)
        .map(|p| validation::phone(&p))
        .transpose()?;

    if email.is_none() && phone.is_none() {
        return Err(ApiError::BadRequest(
            "provide an email or a phone number".to_string(),
        ));
    }

    let first_name = clean(body.first_name)
        .map(|n| validation::name(&n, "first name"))
        .transpose()?;
    let last_name = clean(body.last_name)
        .map(|n| validation::name(&n, "last name"))
        .transpose()?;
    let nickname = clean(body.nickname)
        .map(|n| validation::nickname(&n))
        .transpose()?;

    if let Some(dob) = body.date_of_birth {
        if dob > Utc::now().date_naive() {
            return Err(ApiError::BadRequest(
                "date of birth cannot be in the future".to_string(),
            ));
        }
    }

    // Username must not be in any active user's current or history.
    // The DB unique constraint only covers current usernames — history
    // reservation has to be checked here explicitly.
    if !db::users::username_available(&state.db, &username, uuid::Uuid::nil()).await? {
        return Err(ApiError::Conflict("username already taken".to_string()));
    }

    // ---- hash the password (CPU heavy, so off the async threads) ----
    let password = body.password;
    let hash = tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
    })
    .await
    .map_err(|_| ApiError::Internal("could not hash password".to_string()))?
    .map_err(|_| ApiError::Internal("could not hash password".to_string()))?;

    // ---- save the user and their password account (one transaction) ----
    let new_user = db::users::NewUser {
        username: &username,
        nickname: nickname.as_deref(),
        first_name: first_name.as_deref(),
        last_name: last_name.as_deref(),
        email: email.as_deref(),
        phone: phone.as_deref(),
        date_of_birth: body.date_of_birth,
    };

    match db::users::create_with_password(&state.db, new_user, &hash).await {
        Ok(user) => {
            // New username — add it to the bloom filter so subsequent
            // check-username calls for this name hit the fast path.
            state.username_bloom.insert(&user.username);
            tracing::info!("new user registered: {}", user.username);
            Ok((StatusCode::CREATED, Json(user)))
        }
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            let msg = match e.constraint() {
                Some("users_phone_key") => "phone number already registered",
                Some("users_email_key") => "email already registered",
                _ => "username already taken",
            };
            tracing::warn!("registration rejected: {msg}");
            Err(ApiError::Conflict(msg.to_string()))
        }
        Err(err) => {
            tracing::error!("create user failed: {err}");
            Err(ApiError::Internal("could not create user".to_string()))
        }
    }
}
//#############################################################################################################################

//Login request data types
#[derive(Deserialize)]
pub struct LoginRequest {
    identifier: String, // username, email or phone number
    password: String,
    device_name: Option<String>, // e.g. "Zuby's Pixel 8" (optional)
    client: Option<String>,      // "web" = cookie; anything else = token in the JSON body
}

//Login response data types
#[derive(Serialize)]
pub struct LoginResponse {
    user: db::users::User,
    access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    token_type: &'static str,
    expires_in: i64, // access token lifetime in seconds
}

// one message for every login failure, so attackers can't tell
// whether the username/email/phone exists
fn invalid_credentials() -> ApiError {
    ApiError::Unauthorized("invalid credentials".to_string())
}

//##############################################################################################################################################################################
///Users login handler.
pub async fn login_user(
    State(state): State<AppState>,
    _limit: LoginLimit,
    OptionalClientIp(client_ip): OptionalClientIp,
    headers: HeaderMap,
    AppJson(body): AppJson<LoginRequest>,
) -> Result<Response, ApiError> {
    let identifier = body.identifier.trim().to_lowercase();
    if identifier.is_empty() || body.password.is_empty() {
        tracing::warn!("login failed: identifier or password is empty");
        return Err(ApiError::BadRequest(
            "identifier and password are required".to_string(),
        ));
    }

    // Phones are stored in E.164 form ("+2348012345678") but users often
    // type them with spaces or dashes. Normalize the input for the phone
    // lookup only; username and email matching are unaffected.
    let phone_candidate = validation::normalize_phone_lookup(&identifier);

    // Optional X-Device-Id header links this session to the device that
    // created it, so device revocation can kill the session later.
    let device_id: Option<Uuid> = headers
        .get("x-device-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            Uuid::parse_str(s)
                .map_err(|_| ApiError::BadRequest("invalid x-device-id header".to_string()))
        })
        .transpose()?;

    // ---- 1. look up the account (it is fine if there isn't one yet) ----
    let credential =
        db::users::find_credential(&state.db, &identifier, phone_candidate.as_deref()).await?;

    // ---- 2. ALWAYS verify a password, even when the user does not exist ----
    let (account, stored_hash) = match credential {
        Some(c) => {
            let banned = c.is_banned();
            (Some((c.user_id, banned)), c.password_hash)
        }
        None => (None, state.dummy_hash.clone()),
    };

    let password = body.password;
    let password_ok = tokio::task::spawn_blocking(move || match PasswordHash::new(&stored_hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    })
    .await
    .map_err(|_| ApiError::Internal("password check failed".to_string()))?;

    let (user_id, banned) = match (account, password_ok) {
        (Some(account), true) => account,
        (Some((user_id, _)), false) => {
            tracing::warn!("user {user_id} failed to log in: invalid password");
            return Err(invalid_credentials());
        }
        (None, _) => {
            tracing::warn!("login failed: no matching user");
            return Err(invalid_credentials());
        }
    };

    // ---- 2.5 check if the user is banned (only after the password is correct) ----
    if banned {
        return Err(ApiError::Forbidden(
            "this account has been suspended".to_string(),
        ));
    }

    // ---- 3. load the user ----
    let user = db::users::find_by_id(&state.db, user_id)
        .await?
        .ok_or_else(invalid_credentials)?;

    // ---- 4. create the session (stores only the HASH of the refresh token) ----
    let (refresh_token, token_hash) = tokens::new_refresh_token();
    let device_name = clean(body.device_name);
    let user_agent = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let ip_string = client_ip.map(|ip| ip.to_string());
    let expires_at = Utc::now() + Duration::days(tokens::SESSION_DAYS);

    let session_id = db::sessions::create(
        &state.db,
        user.id,
        device_id,
        &token_hash,
        device_name.as_deref(),
        user_agent,
        ip_string.as_deref(),
        expires_at,
    )
    .await?;

    // ---- 5. create the short-lived JWT access token ----
    let access_token = tokens::create_access_token(&state.jwt_secret, user.id, session_id)
        .map_err(|e| {
            tracing::error!("could not create access token: {e}");
            ApiError::Internal(format!("could not create access token: {e}"))
        })?;

    let use_cookie = body.client.as_deref() == Some("web");

    tracing::info!("user {} logged in", user.id);

    let mut response = Json(LoginResponse {
        user,
        access_token,
        refresh_token: (!use_cookie).then(|| refresh_token.clone()),
        token_type: "Bearer",
        expires_in: tokens::ACCESS_TOKEN_MINUTES * 60,
    })
    .into_response();

    if use_cookie {
        let max_age = tokens::SESSION_DAYS * 24 * 60 * 60;
        let cookie = HeaderValue::from_str(&cookies::refresh_cookie(&refresh_token, max_age))
            .map_err(|_| ApiError::Internal("could not build cookie".to_string()))?;
        response.headers_mut().append(SET_COOKIE, cookie);
    }

    Ok(response)
}

//##############################################################################################################################################################################
//refresh token
// Mobile apps send the token in the JSON body. Browsers send nothing:
// the HttpOnly cookie travels automatically.
#[derive(Deserialize)]
pub struct RefreshRequest {
    refresh_token: String,
}

#[derive(Serialize)]
pub struct RefreshResponse {
    user: db::users::User,
    access_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    token_type: &'static str,
    expires_in: i64,
}

//##############################################################################################################################################################################
///Refresh handler: swaps a valid refresh token for a new access token AND a new
///refresh token (rotation). The old refresh token stops working immediately.
pub async fn refresh_token(
    State(state): State<AppState>,
    _limit: RefreshLimit,
    headers: HeaderMap,
    body: Option<Json<RefreshRequest>>,
) -> Result<Response, ApiError> {
    // ---- 1. where did the token come from? ----
    // The cookie wins. The answer is sent back the same way the token arrived,
    // so a browser never receives the refresh token in JSON
    let (presented, from_cookie) = match cookies::read_refresh_cookie(&headers) {
        Some(token) => (token, true),
        None => match body {
            Some(Json(b)) => (b.refresh_token, false),
            None => {
                return Err(ApiError::Unauthorized("refresh token required".to_string()));
            }
        },
    };

    // ---- 2. rotate the token (one atomic database query) ----
    let old_hash = tokens::hash_token(&presented);
    let (new_token, new_hash) = tokens::new_refresh_token();
    let new_expires_at = Utc::now() + Duration::days(tokens::SESSION_DAYS);

    // `rotated` is false when we lost a race and did NOT issue a new token
    let (session, rotated) =
        match db::sessions::rotate(&state.db, &old_hash, &new_hash, new_expires_at).await? {
            Some(session) => (session, true),
            None => {
                // No active session matched the token. Was it replaced a moment ago?
                if let Some(session) =
                    db::sessions::find_recently_rotated(&state.db, &old_hash).await?
                {
                    if !from_cookie {
                        // We cannot hand out the newer token (only its hash is stored).
                        // The client already got it from the winning request and
                        // should retry with that one.
                        return Err(ApiError::Conflict(
                            "refresh token was just replaced; use the newest one".to_string(),
                        ));
                    }
                    // Browser: the winning request already set the new cookie in the
                    // shared cookie jar. Just issue an access token, change nothing.
                    tracing::info!(
                        "concurrent refresh tolerated for session {}",
                        session.session_id
                    );
                    (session, false)
                } else {
                    // Outside the window: a genuinely old token was replayed.
                    if let Some(user_id) =
                        db::sessions::revoke_if_reused(&state.db, &old_hash).await?
                    {
                        tracing::warn!(
                            "refresh token reuse detected: session revoked for user {user_id}"
                        );
                    }

                    let mut response =
                        ApiError::Unauthorized("invalid refresh token".to_string()).into_response();

                    //clears invalid refresh token cookie if it was sent in the request
                    if from_cookie {
                        let clear = HeaderValue::from_str(&cookies::clear_refresh_cookie())
                            .map_err(|_| {
                                ApiError::Internal("could not build cookie".to_string())
                            })?;
                        response.headers_mut().append(SET_COOKIE, clear);
                    }

                    return Ok(response);
                }
            }
        };

    let user = db::users::find_by_id(&state.db, session.user_id)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("invalid refresh token".to_string()))?;

    // ---- 3. new short-lived access token (same session id) ----
    let access_token =
        tokens::create_access_token(&state.jwt_secret, session.user_id, session.session_id)
            .map_err(|e| ApiError::Internal(format!("could not create access token: {e}")))?;

    // ---- 4. respond the same way the token arrived ----
    let mut response = Json(RefreshResponse {
        user,
        access_token,
        refresh_token: (!from_cookie).then(|| new_token.clone()),
        token_type: "Bearer",
        expires_in: tokens::ACCESS_TOKEN_MINUTES * 60,
    })
    .into_response();

    // only set a cookie when we really rotated; a tolerated race keeps the
    // cookie the winning request already set
    if from_cookie && rotated {
        let max_age = tokens::SESSION_DAYS * 24 * 60 * 60;
        let cookie = HeaderValue::from_str(&cookies::refresh_cookie(&new_token, max_age))
            .map_err(|_| ApiError::Internal("could not build cookie".to_string()))?;
        response.headers_mut().append(SET_COOKIE, cookie);
    }

    tracing::info!(
        "session {} refreshed for user {} (rotated: {rotated})",
        session.session_id,
        session.user_id
    );
    Ok(response)
}

//##############################################################################################################################################################################
//logout request
// Mobile apps send the refresh token in the body. Browsers send nothing:
// the cookie travels automatically.
#[derive(Deserialize)]
pub struct LogoutRequest {
    refresh_token: String,
}

//##############################################################################################################################################################################
///Users logout handler: revokes the session that owns the refresh token and,
///for browsers, clears the cookie.
pub async fn logout_user(
    State(state): State<AppState>,
    _limit: LogoutLimit,
    headers: HeaderMap,
    body: Option<Json<LogoutRequest>>,
) -> Result<Response, ApiError> {
    // ---- 1. find the refresh token (cookie first, then body) ----
    let (presented, from_cookie) = match cookies::read_refresh_cookie(&headers) {
        Some(token) => (Some(token), true),
        None => (body.map(|Json(b)| b.refresh_token), false),
    };

    // ---- 2. revoke its session ----
    // A database error returns 500 on purpose: the session is still active,
    // so the client must know the logout did not happen and can retry.
    if let Some(token) = presented {
        let token_hash = tokens::hash_token(&token);
        let revoked = db::sessions::revoke_by_token_hash(&state.db, &token_hash).await?;
        tracing::info!("logout: {revoked} session(s) revoked");
    }

    // ---- 3. always answer 204 (logging out twice is not an error) ----
    let mut response = StatusCode::NO_CONTENT.into_response();

    if from_cookie {
        let clear = HeaderValue::from_str(&cookies::clear_refresh_cookie())
            .map_err(|_| ApiError::Internal("could not build cookie".to_string()))?;
        response.headers_mut().append(SET_COOKIE, clear);
    }

    Ok(response)
}
//##############################################################################################################################################################################
//Access token refresh request data types
// Mobile apps send the refresh token in the body. Browsers send nothing:
// the HttpOnly cookie travels automatically.
#[derive(Deserialize)]
pub struct AccessTokenRequest {
    refresh_token: String,
}

// Only an access token comes back, never a refresh token, so there is
// nothing sensitive for a browser to receive in the JSON.
#[derive(Serialize)]
pub struct AccessTokenResponse {
    user: db::users::User,
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
}

//##############################################################################################################################################################################
///Access token refresh handler: checks the refresh token FIRST and, only if it
///belongs to an active session, returns a new access token. The refresh token
///itself is NOT rotated (use /refresh for rotation).
pub async fn refresh_access_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<AccessTokenRequest>>,
) -> Result<Json<AccessTokenResponse>, ApiError> {
    // ---- 1. the refresh token comes from the cookie (web) or the body (mobile) ----
    let presented = match cookies::read_refresh_cookie(&headers) {
        Some(token) => token,
        None => match body {
            Some(Json(b)) => b.refresh_token,
            None => {
                return Err(ApiError::Unauthorized("refresh token required".to_string()));
            }
        },
    };

    // ---- 2. check the refresh token first ----
    // It must be the CURRENT token of a session that is not revoked or expired,
    // whose user is not deleted or banned.
    let session =
        db::sessions::find_active_by_token_hash(&state.db, &tokens::hash_token(&presented))
            .await?
            .ok_or_else(|| ApiError::Unauthorized("invalid refresh token".to_string()))?;

    // ---- 2.5 load the user (same lookup login and /refresh use) ----
    let user = db::users::find_by_id(&state.db, session.user_id)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("invalid refresh token".to_string()))?;

    // ---- 3. only now create the new access token ----
    let access_token =
        tokens::create_access_token(&state.jwt_secret, session.user_id, session.session_id)
            .map_err(|e| ApiError::Internal(format!("could not create access token: {e}")))?;

    tracing::info!("access token refreshed for user {}", user.id);

    Ok(Json(AccessTokenResponse {
        user,
        access_token,
        token_type: "Bearer",
        expires_in: tokens::ACCESS_TOKEN_MINUTES * 60,
    }))
}
//##############################################################################################################################################################################

#[derive(Deserialize)]
pub struct CheckUsernameQuery {
    username: String,
}

#[derive(Serialize)]
pub struct CheckUsernameResponse {
    pub available: bool,
}

/// GET /api/auth/check-username?username=<name>
///
/// Public — no auth required. Returns whether an active user with that
/// username does NOT already exist, so the frontend can show a
/// "username available" checkmark. Normalises the same way
/// registration does (trim + lowercase).
///
/// `available: false` when the username is taken OR empty/invalid —
/// the frontend treats both as "cannot use this".
pub async fn check_username(
    State(state): State<AppState>,
    OptionalAuth(maybe_auth): OptionalAuth,
    AppQuery(params): AppQuery<CheckUsernameQuery>,
) -> Result<Json<CheckUsernameResponse>, ApiError> {
    let username = params.username.trim().to_lowercase();

    let available = if username.is_empty() || validation::is_reserved_username(&username) {
        false
    } else if !state.username_bloom.might_contain(&username) {
        // Fast path: not in bloom → not current, not history → available
        // to anyone.
        true
    } else {
        // Bloom says maybe. Full DB check with ownership exception for
        // logged-in callers.
        let for_user = maybe_auth.map(|a| a.user_id).unwrap_or(uuid::Uuid::nil());
        db::users::username_available(&state.db, &username, for_user).await?
    };

    Ok(Json(CheckUsernameResponse { available }))
}

//##########################################################################################################################

pub async fn reset_password() {
    //Implementation of reset password
}
