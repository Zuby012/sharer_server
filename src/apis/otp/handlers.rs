// Both handlers need a logged-in user, so the otp routes must sit behind the
// require_auth middleware. Without it, `Extension<AuthUser>`
// fails with a 500.

use crate::{
    auth_middleware::AuthUser, db, error::ApiError, extractors::AppJson, otp_code, state::AppState,
};
use axum::{Extension, Json, extract::State};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};

const PURPOSE_VERIFY_EMAIL: &str = "verify_email";
const CODE_VALID_MINUTES: i64 = 10; // how long a code works
const RESEND_COOLDOWN_SECONDS: i64 = 60; // minimum wait between two codes
const MAX_CODES_PER_HOUR: i64 = 5; // stops email flooding and wasted sends
const MAX_ATTEMPTS: i32 = 5; // wrong guesses allowed per code

// "zuby@example.com" -> "z***@example.com"
fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            format!("{}***@{}", local.chars().next().unwrap_or('*'), domain)
        }
        None => "***".to_string(),
    }
}

//##############################################################################################################################################################################
#[derive(Serialize)]
pub struct OtpSentResponse {
    message: &'static str,
    sent_to: String,   // masked
    expires_in: i64,   // seconds the code stays valid
    resend_after: i64, // seconds until another code can be requested
}

///Sends a verification code to the logged-in user's email address.
pub async fn request_otp(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
) -> Result<Json<OtpSentResponse>, ApiError> {
    // ---- 1. the user's email, and whether it still needs verifying ----
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("invalid session".to_string()))?;

    if user.email_verified {
        return Err(ApiError::Conflict("email already verified".to_string()));
    }
    let email = user
        .email
        .ok_or_else(|| ApiError::BadRequest("your account has no email address".to_string()))?;

    // ---- 2. cooldown and hourly cap ----
    let (seconds_since_last, sent_last_hour) =
        db::verifications::recent_activity(&state.db, &email, PURPOSE_VERIFY_EMAIL).await?;

    if let Some(seconds) = seconds_since_last {
        if seconds < RESEND_COOLDOWN_SECONDS {
            return Err(ApiError::TooManyRequests(format!(
                "please wait {} seconds before requesting another code",
                RESEND_COOLDOWN_SECONDS - seconds
            )));
        }
    }
    if sent_last_hour >= MAX_CODES_PER_HOUR {
        return Err(ApiError::TooManyRequests(
            "too many codes requested, try again later".to_string(),
        ));
    }

    // ---- 3. create the code and store only its hash ----
    let code = otp_code::generate_code();
    let code_hash = otp_code::hash_code(&state.jwt_secret, &email, PURPOSE_VERIFY_EMAIL, &code);
    let expires_at = Utc::now() + Duration::minutes(CODE_VALID_MINUTES);

    let verification_id = db::verifications::create(
        &state.db,
        &email,
        PURPOSE_VERIFY_EMAIL,
        &code_hash,
        expires_at,
    )
    .await?;

    // ---- 4. email it through Resend ----
    if let Err(err) = state
        .mailer
        .send_verification_code(&email, &code, CODE_VALID_MINUTES)
        .await
    {
        // the email never left, so remove the code: the cooldown must not
        // punish the user for our failure
        let _ = db::verifications::delete(&state.db, verification_id).await;
        return Err(err);
    }

    tracing::info!("verification code sent to user {}", auth.user_id);

    Ok(Json(OtpSentResponse {
        message: "verification code sent",
        sent_to: mask_email(&email),
        expires_in: CODE_VALID_MINUTES * 60,
        resend_after: RESEND_COOLDOWN_SECONDS,
    }))
}

//##############################################################################################################################################################################
#[derive(Deserialize)]
pub struct VerifyOtpRequest {
    code: String,
}

///Checks the code the user typed and, if correct, marks their email as verified.
pub async fn verify_otp(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthUser>,
    AppJson(body): AppJson<VerifyOtpRequest>,
) -> Result<Json<db::users::User>, ApiError> {
    // ---- 1. the code must look like a code ----
    let code = body.code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(ApiError::BadRequest("code must be 6 digits".to_string()));
    }

    // ---- 2. the user's email ----
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("invalid session".to_string()))?;

    if user.email_verified {
        return Err(ApiError::Conflict("email already verified".to_string()));
    }
    let email = user
        .email
        .ok_or_else(|| ApiError::BadRequest("your account has no email address".to_string()))?;

    // ---- 3. the newest code that is still usable ----
    let verification = db::verifications::find_active(&state.db, &email, PURPOSE_VERIFY_EMAIL)
        .await?
        .ok_or_else(|| {
            ApiError::BadRequest("no active code, please request a new one".to_string())
        })?;

    // ---- 4. count this guess BEFORE comparing ----
    if !db::verifications::register_attempt(&state.db, verification.id, MAX_ATTEMPTS).await? {
        return Err(ApiError::TooManyRequests(
            "too many wrong attempts, please request a new code".to_string(),
        ));
    }

    // ---- 5. compare hashes ----
    let given = otp_code::hash_code(&state.jwt_secret, &email, PURPOSE_VERIFY_EMAIL, code);
    if !otp_code::constant_time_eq(&verification.code_hash, &given) {
        tracing::warn!("wrong verification code for user {}", auth.user_id);
        return Err(ApiError::BadRequest("incorrect code".to_string()));
    }

    // ---- 6. mark the code used and the email verified (one transaction) ----
    let done = db::verifications::complete_email_verification(
        &state.db,
        verification.id,
        auth.user_id,
        &email,
    )
    .await?;

    if !done {
        return Err(ApiError::BadRequest(
            "this code can no longer be used, please request a new one".to_string(),
        ));
    }

    // ---- 7. return the updated user ----
    let user = db::users::find_by_id(&state.db, auth.user_id)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("invalid session".to_string()))?;

    tracing::info!("email verified for user {}", user.id);
    Ok(Json(user))
}
//##############################################################################################################################################################################
