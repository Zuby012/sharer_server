use crate::{
    cookies, db, error::ApiError, extractors::AppJson, state::AppState, tokens, validation,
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

    // ---- 1. find the user's password account ----
    let credential = db::users::find_credential(&state.db, &identifier)
        .await?
        .ok_or_else(|| {
            tracing::warn!("login failed: no matching user");
            invalid_credentials()
        })?;

    let banned = credential.is_banned();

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
        tracing::warn!(
            "user {} failed to log in: invalid password",
            credential.user_id
        );
        return Err(invalid_credentials());
    }

    // ---- 2.5 check if the user is banned ----
    if banned {
        return Err(ApiError::Forbidden(
            "this account has been suspended".to_string(),
        ));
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

    let session_id = db::sessions::create(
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

pub async fn refresh_token() {
    //Implementation for refreshing the token
}

pub async fn logout_user() {
    //Implementation for user logout
}

pub async fn reset_password() {
    //Implementation of reset password
}
