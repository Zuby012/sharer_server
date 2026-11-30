use crate::{db, error::ApiError, extractors::AppJson, sessions, state::AppState, tokens};
use argon2::{
    Argon2, PasswordHasher, PasswordVerifier,
    password_hash::{PasswordHash, SaltString},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header::USER_AGENT},
};
use chrono::{Duration, NaiveDate, Utc};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};

//Registration requestdata types
#[derive(Deserialize)]
pub struct RegisterRequest {
    username: String,
    nickname: Option<String>,
    first_name: String,
    last_name: String,
    phone: Option<String>,
    email: Option<String>,
    date_of_birth: Option<NaiveDate>,
    password: String,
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
    AppJson(body): AppJson<RegisterRequest>, // extract the JSON body
) -> Result<(StatusCode, Json<db::users::User>), ApiError> {
    let username = body.username.trim().to_lowercase(); // normalize username to lowercase
    let nickname = clean(body.nickname); // optional display name
    let first_name = body.first_name.trim().to_string(); // trim whitespace from first name
    let last_name = body.last_name.trim().to_string(); // trim whitespace from last name
    let phone = clean(body.phone); // clean phone number
    let email = clean(body.email).map(|e| e.to_lowercase()); // clean useremail 

    // ---- validation ----
    if !(3..=30).contains(&username.len())
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(ApiError::BadRequest(
            "username must be 3-30 characters: letters, numbers or underscore".to_string(),
        ));
    }
    // nickname is optional, but if provided, must be <= 50 characters
    if let Some(n) = &nickname {
        if n.chars().count() > 50 {
            return Err(ApiError::BadRequest(
                "nickname must be 50 characters or fewer".to_string(),
            ));
        }
    }
    // first and last name are required, but can be any length
    if first_name.is_empty() || last_name.is_empty() {
        return Err(ApiError::BadRequest(
            "first name and last name are required".to_string(),
        ));
    }
    // phone and email are optional, but at least one must be provided
    if phone.is_none() && email.is_none() {
        return Err(ApiError::BadRequest(
            "provide a phone number or an email".to_string(),
        ));
    }
    // validate phone and email formats if provided
    if let Some(p) = &phone {
        let valid = p.starts_with('+')
            && (8..=15).contains(&(p.len() - 1))
            && p[1..].chars().all(|c| c.is_ascii_digit());
        if !valid {
            return Err(ApiError::BadRequest(
                "phone must be in international format, e.g. +2348012345678".to_string(),
            ));
        }
    }
    if let Some(e) = &email {
        if !e.contains('@') || e.len() < 5 {
            return Err(ApiError::BadRequest("invalid email address".to_string()));
        }
    }
    // validate date of birth if provided
    if let Some(dob) = body.date_of_birth {
        if dob > chrono::Utc::now().date_naive() {
            return Err(ApiError::BadRequest(
                "date of birth cannot be in the future".to_string(),
            ));
        }
    }
    // password must be at least 8 characters
    if body.password.len() < 8 {
        return Err(ApiError::BadRequest(
            "password must be at least 8 characters".to_string(),
        ));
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
        first_name: &first_name,
        last_name: &last_name,
        email: email.as_deref(),
        phone: phone.as_deref(),
        date_of_birth: body.date_of_birth,
    };

    match db::users::create_with_password(&state.db, new_user, &hash).await {
        Ok(user) => {
            tracing::info!("new user registered: {}", user.username);
            Ok((StatusCode::CREATED, Json(user)))
        }
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            let msg = match e.constraint() {
                Some("users_phone_key") => {
                    tracing::error!("create user failed: {e}");
                    "phone number already registered"
                }
                Some("users_email_key") => {
                    tracing::error!("create user failed: {e}");
                    "email already registered"
                }
                _ => {
                    tracing::error!("create user failed: {e}");
                    "username already taken"
                }
            };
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
}

//Login response data types
#[derive(Serialize)]
pub struct LoginResponse {
    user: db::users::User,
    access_token: String,
    refresh_token: String,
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
    headers: HeaderMap,
    AppJson(body): AppJson<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let identifier = body.identifier.trim().to_lowercase();
    if identifier.is_empty() || body.password.is_empty() {
        tracing::error!("login failed: identifier or password is empty");
        return Err(ApiError::BadRequest(
            "identifier and password are required".to_string(),
        ));
    }

    // ---- 1. find the user's password account ----
    let credential = db::users::find_credential(&state.db, &identifier)
        .await
        .map_err(|e| {
            tracing::error!(
                "LOGIN FAILED {}: user {} failed to log in: invalid identifier",
                e,
                identifier
            );
            ApiError::Unauthorized("invalid credentials".to_string())
        })?
        .ok_or_else(invalid_credentials)?;

    // ---- 2. verify the password (CPU heavy, so off the async threads) ----
    let password = body.password;
    let stored_hash = credential.password_hash;
    let password_ok = tokio::task::spawn_blocking(move || match PasswordHash::new(&stored_hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    })
    .await
    .map_err(|_| ApiError::Internal("password check failed".to_string()))?;

    if !password_ok {
        tracing::error!(
            "user {} failed to log in: invalid password",
            credential.user_id
        );
        return Err(invalid_credentials());
    }

    // ---- 3. load the user ----
    let user = db::users::find_by_id(&state.db, credential.user_id)
        .await?
        .ok_or_else(invalid_credentials)?;

    // ---- 4. create the session (stores only the HASH of the refresh token) ----
    let (refresh_token, token_hash) = tokens::new_refresh_token();
    let device_name = clean(body.device_name);
    let user_agent = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let expires_at = Utc::now() + Duration::days(tokens::SESSION_DAYS);

    let session_id = sessions::create(
        &state.db,
        user.id,
        &token_hash,
        device_name.as_deref(),
        user_agent,
        expires_at,
    )
    .await?;

    // ---- 5. create the short-lived JWT access token ----
    let access_token = tokens::create_access_token(&state.jwt_secret, user.id, session_id)
        .map_err(|e| {
            tracing::error!("could not create access token: {e}");
            ApiError::Internal(format!("could not create access token: {e}"))
        })?;

    tracing::info!("user {} logged in", user.id);
    Ok(Json(LoginResponse {
        user,
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: tokens::ACCESS_TOKEN_MINUTES * 60,
    }))
}

pub async fn logout_user() {
    //Implementation for user logout
}

pub async fn reset_password() {
    //Implementation of reset password
}
