use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// How long a JWT access token is valid.
pub const ACCESS_TOKEN_MINUTES: i64 = 15;
/// How long a session (refresh token) is valid.
pub const SESSION_DAYS: i64 = 30;

/// The data stored inside the JWT.
#[derive(Serialize, Deserialize)]
pub struct Claims {
    pub sub: Uuid, // user id
    pub sid: Uuid, // session id (just a label, NOT a secret)
    pub iat: i64,  // issued at (unix seconds)
    pub exp: i64,  // expires at (unix seconds)
}

/// Creates a signed, short-lived JWT access token.
pub fn create_access_token(
    secret: &str,
    user_id: Uuid,
    session_id: Uuid,
) -> Result<String, jsonwebtoken::errors::Error> {
    let now = Utc::now();
    let claims = Claims {
        sub: user_id,
        sid: session_id,
        iat: now.timestamp(),
        exp: (now + Duration::minutes(ACCESS_TOKEN_MINUTES)).timestamp(),
    };

    encode(
        &Header::default(), // HS256
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
}

/// Generates a random refresh token.
/// Returns (token_for_the_client, hash_for_the_database).
pub fn new_refresh_token() -> (String, String) {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);

    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let hash = hash_token(&token);
    (token, hash)
}

/// SHA-256 of a token, as hex. Only this hash is stored in the database.
pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Verifies the signature and returns the claims EVEN IF the
/// token has expired. The caller must check `claims.exp` itself.
/// A forged or tampered token still fails here.
pub fn decode_access_token(
    secret: &str,
    token: &str,
) -> Result<Claims, jsonwebtoken::errors::Error> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = false; // expiry is handled by the middleware

    decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map(|data| data.claims)
}
