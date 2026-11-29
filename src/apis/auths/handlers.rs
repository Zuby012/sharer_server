use crate::{db, error::ApiError, extractors::AppJson, state::AppState};
use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
use axum::{Json, extract::State, http::StatusCode};
use chrono::NaiveDate;
use rand_core::OsRng;
use serde::Deserialize;

//users registration data types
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
        Ok(user) => Ok((StatusCode::CREATED, Json(user))),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            let msg = match e.constraint() {
                Some("users_phone_key") => "phone number already registered",
                Some("users_email_key") => "email already registered",
                _ => "username already taken",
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

pub async fn login_user() {
    //Impementation for user login
}

pub async fn logout_user() {
    //Implementation for user logout
}

pub async fn username_availabel() {
    //Implimentation for user name avaiabiity
}

pub async fn change_password() {
    //Implimentation of change password
}

pub async fn reset_password() {
    //Implementation of reset password
}
