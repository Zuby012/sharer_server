//! OAuth login / registration via the authorization-code flow with PKCE.
//!
//! `tower-sessions` is used ONLY for the short-lived handshake state:
//! the CSRF `state` value and the PKCE verifier. The actual app
//! authentication after the callback still uses the existing JWT +
//! refresh-cookie system, exactly like `login_user`.

use axum::{
    Router,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, header::USER_AGENT},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use chrono::{Duration, Utc};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet, EndpointSet,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::BasicClient,
};
use oauth2_reqwest::ReqwestClient;
use serde::Deserialize;
use std::collections::HashMap;
use tower_sessions::{MemoryStore, Session, SessionManagerLayer, cookie::SameSite};
use uuid::Uuid;

use crate::{cookies, db, error::ApiError, state::AppState, tokens};

const SESSION_STATE: &str = "oauth_state";
const SESSION_PKCE: &str = "oauth_pkce";
const SESSION_PROVIDER: &str = "oauth_provider";
const SESSION_DEVICE_ID: &str = "oauth_device_id";

/// A `BasicClient` with the authorization and token endpoints configured
/// (and nothing else). This is the type that has `authorize_url` and
/// `exchange_code` available.
type ConfiguredClient = BasicClient<
    EndpointSet,    // HasAuthUrl
    EndpointNotSet, // HasDeviceAuthUrl
    EndpointNotSet, // HasIntrospectionUrl
    EndpointNotSet, // HasRevocationUrl
    EndpointSet,    // HasTokenUrl
>;

#[derive(Deserialize)]
pub struct OAuthLoginQuery {
    /// Optional device id. The frontend passes this on the OAuth start URL
    /// (?device_id=<uuid>) so the session that gets created in the callback
    /// is linked to the device. Without it, the session's device_id is NULL
    /// and cannot be revoked by device revocation.
    device_id: Option<String>,
}

/// One configured provider. The same `BasicClient` type works for
/// Google, GitHub and any other OAuth2 provider once both the
/// authorization and token URLs are set.
#[derive(Clone)]
pub struct OAuthClients {
    pub clients: HashMap<String, ConfiguredClient>,
    pub http: reqwest::Client,
    pub redirect_base: String,
    pub frontend_url: String,
}

impl OAuthClients {
    pub fn from_env() -> Self {
        let redirect_base = std::env::var("OAUTH_REDIRECT_BASE")
            .unwrap_or_else(|_| "http://localhost:3000".to_string());
        let frontend_url =
            std::env::var("FRONTEND_URL").unwrap_or_else(|_| "http://localhost:3000".to_string());

        // Do not follow redirects on token requests.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("could not build OAuth HTTP client");

        let mut clients = HashMap::new();

        // ---- Google ----
        if let (Ok(id), Ok(secret)) = (
            std::env::var("OAUTH_GOOGLE_CLIENT_ID"),
            std::env::var("OAUTH_GOOGLE_CLIENT_SECRET"),
        ) {
            clients.insert(
                "google".to_string(),
                build_client(
                    &id,
                    &secret,
                    "https://accounts.google.com/o/oauth2/v2/auth",
                    "https://oauth2.googleapis.com/token",
                    &format!("{redirect_base}/api/auth/oauth/google/callback"),
                ),
            );
        }

        // ---- GitHub ----
        if let (Ok(id), Ok(secret)) = (
            std::env::var("OAUTH_GITHUB_CLIENT_ID"),
            std::env::var("OAUTH_GITHUB_CLIENT_SECRET"),
        ) {
            clients.insert(
                "github".to_string(),
                build_client(
                    &id,
                    &secret,
                    "https://github.com/login/oauth/authorize",
                    "https://github.com/login/oauth/access_token",
                    &format!("{redirect_base}/api/auth/oauth/github/callback"),
                ),
            );
        }

        if clients.is_empty() {
            tracing::warn!("no OAuth providers configured");
        }

        Self {
            clients,
            http,
            redirect_base,
            frontend_url,
        }
    }
}

fn build_client(
    client_id: &str,
    client_secret: &str,
    auth_url: &str,
    token_url: &str,
    redirect_uri: &str,
) -> ConfiguredClient {
    BasicClient::new(ClientId::new(client_id.to_string()))
        .set_client_secret(ClientSecret::new(client_secret.to_string()))
        .set_auth_uri(AuthUrl::new(auth_url.to_string()).expect("invalid auth URL"))
        .set_token_uri(TokenUrl::new(token_url.to_string()).expect("invalid token URL"))
        .set_redirect_uri(RedirectUrl::new(redirect_uri.to_string()).expect("invalid redirect URI"))
}

pub fn router() -> Router<AppState> {
    // The session layer is applied only to the OAuth routes.
    let secure = std::env::var("OAUTH_COOKIE_SECURE")
        .map(|v| v != "false")
        .unwrap_or(true);

    Router::new()
        .route("/{provider}", get(handlers::login))
        .route("/{provider}/callback", get(handlers::callback))
        .layer(
            SessionManagerLayer::new(MemoryStore::default())
                .with_secure(secure)
                .with_same_site(SameSite::Lax),
        )
}

mod handlers {
    use super::*;

    /// GET /api/auth/oauth/{provider}
    ///
    /// Generates a CSRF state token and a PKCE verifier, stores both
    /// in the tower-session, and redirects the browser to the provider.
    pub async fn login(
        State(state): State<AppState>,
        Path(provider): Path<String>,
        Query(params): Query<OAuthLoginQuery>,
        session: Session,
    ) -> Result<Redirect, ApiError> {
        let client =
            state.oauth.clients.get(&provider).ok_or_else(|| {
                ApiError::BadRequest(format!("unknown OAuth provider: {provider}"))
            })?;

        let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();

        let mut builder = client
            .authorize_url(CsrfToken::new_random)
            .set_pkce_challenge(pkce_challenge);

        // Provider-specific scopes.
        match provider.as_str() {
            "google" => {
                builder = builder
                    .add_scope(Scope::new("openid".to_string()))
                    .add_scope(Scope::new("email".to_string()))
                    .add_scope(Scope::new("profile".to_string()));
            }
            "github" => {
                builder = builder
                    .add_scope(Scope::new("read:user".to_string()))
                    .add_scope(Scope::new("user:email".to_string()));
            }
            _ => {}
        }

        let (auth_url, csrf_state) = builder.url();

        session
            .insert(SESSION_STATE, csrf_state.secret().to_string())
            .await
            .map_err(|e| ApiError::Internal(format!("could not store OAuth state: {e}")))?;
        session
            .insert(SESSION_PKCE, pkce_verifier.secret().to_string())
            .await
            .map_err(|e| ApiError::Internal(format!("could not store PKCE verifier: {e}")))?;
        session
            .insert(SESSION_PROVIDER, provider.clone())
            .await
            .map_err(|e| ApiError::Internal(format!("could not store provider: {e}")))?;

        // NEW: store the device_id for the callback to read.
        if let Some(device_id_str) = params.device_id {
            Uuid::parse_str(&device_id_str)
                .map_err(|_| ApiError::BadRequest("invalid device_id".to_string()))?;
            session
                .insert(SESSION_DEVICE_ID, device_id_str)
                .await
                .map_err(|e| ApiError::Internal(format!("could not store device_id: {e}")))?;
        }

        Ok(Redirect::temporary(auth_url.as_str()))
    }

    #[derive(Deserialize)]
    pub struct CallbackParams {
        code: Option<String>,
        state: Option<String>,
        error: Option<String>,
    }

    /// GET /api/auth/oauth/{provider}/callback
    ///
    /// Validates the state, exchanges the code for tokens, fetches the
    /// provider user, finds or creates the local user + OAuth account,
    /// then creates the same app session + refresh cookie that
    /// `login_user` creates. Redirects to the frontend with the access
    /// token in the URL fragment.
    pub async fn callback(
        State(state): State<AppState>,
        Path(provider): Path<String>,
        session: Session,
        Query(params): Query<CallbackParams>,
        headers: HeaderMap,
    ) -> Result<Response, ApiError> {
        // Remove the handshake entries from the session immediately —
        // they are single-use.
        let stored_state: Option<String> = session
            .remove(SESSION_STATE)
            .await
            .map_err(|e| ApiError::Internal(format!("session read failed: {e}")))?;
        let stored_pkce: Option<String> = session
            .remove(SESSION_PKCE)
            .await
            .map_err(|e| ApiError::Internal(format!("session read failed: {e}")))?;
        let stored_provider: Option<String> = session
            .remove(SESSION_PROVIDER)
            .await
            .map_err(|e| ApiError::Internal(format!("session read failed: {e}")))?;
        let stored_device_id: Option<String> = session
            .remove(SESSION_DEVICE_ID)
            .await
            .map_err(|e| ApiError::Internal(format!("session read failed: {e}")))?;

        let device_id: Option<Uuid> = stored_device_id
            .as_deref()
            .and_then(|s| Uuid::parse_str(s).ok());

        // Provider reported an error (user denied, etc.).
        if let Some(err) = params.error {
            return Err(ApiError::BadRequest(format!("oauth provider error: {err}")));
        }

        let code = params
            .code
            .ok_or_else(|| ApiError::BadRequest("missing code".to_string()))?;
        let returned_state = params
            .state
            .ok_or_else(|| ApiError::BadRequest("missing state".to_string()))?;

        let expected_state = stored_state
            .ok_or_else(|| ApiError::BadRequest("no OAuth state in session".to_string()))?;
        let expected_pkce = stored_pkce
            .ok_or_else(|| ApiError::BadRequest("no PKCE verifier in session".to_string()))?;
        let expected_provider = stored_provider
            .ok_or_else(|| ApiError::BadRequest("no OAuth provider in session".to_string()))?;

        if expected_provider != provider {
            return Err(ApiError::BadRequest("OAuth provider mismatch".to_string()));
        }
        if !crate::otp_code::constant_time_eq(&expected_state, &returned_state) {
            return Err(ApiError::BadRequest("invalid OAuth state".to_string()));
        }

        let client =
            state.oauth.clients.get(&provider).ok_or_else(|| {
                ApiError::BadRequest(format!("unknown OAuth provider: {provider}"))
            })?;

        // ---- exchange the code ----
        let http_client = ReqwestClient::from(state.oauth.http.clone());
        let token = client
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(PkceCodeVerifier::new(expected_pkce))
            .request_async(&http_client)
            .await
            .map_err(|e| {
                tracing::error!("OAuth token exchange failed ({provider}): {e}");
                ApiError::BadRequest("could not exchange OAuth code".to_string())
            })?;

        let access_token = token.access_token().secret();

        // ---- fetch the provider user ----
        let provider_user = fetch_provider_user(&state, &provider, access_token)
            .await
            .map_err(|e| {
                tracing::error!("could not fetch {provider} user: {e}");
                ApiError::Internal("could not fetch OAuth profile".to_string())
            })?;

        let email = provider_user
            .email
            .as_deref()
            .ok_or_else(|| ApiError::BadRequest("provider did not return an email".to_string()))?
            .trim()
            .to_lowercase();

        if email.is_empty() {
            return Err(ApiError::BadRequest(
                "provider returned an empty email".to_string(),
            ));
        }

        // ---- resolve local user ----
        let user = resolve_user(&state, &provider, &provider_user, &email).await?;

        // ---- create the app session (same as login_user) ----
        let (refresh_token, token_hash) = tokens::new_refresh_token();
        let device_name = Some(format!("OAuth {provider}"));
        let user_agent = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
        let expires_at = Utc::now() + Duration::days(tokens::SESSION_DAYS);

        let session_id = db::sessions::create(
            &state.db,
            user.id,
            device_id,
            &token_hash,
            device_name.as_deref(),
            user_agent,
            None,
            expires_at,
        )
        .await?;

        let app_access_token = tokens::create_access_token(&state.jwt_secret, user.id, session_id)
            .map_err(|e| {
                tracing::error!("could not create access token: {e}");
                ApiError::Internal("could not create access token".to_string())
            })?;

        // ---- redirect to the frontend with the access token in the fragment ----
        let redirect_url = format!(
            "{}/oauth/callback#access_token={}&expires_in={}",
            state.oauth.frontend_url.trim_end_matches('/'),
            app_access_token,
            tokens::ACCESS_TOKEN_MINUTES * 60
        );

        let mut response = Redirect::temporary(&redirect_url).into_response();

        // Set the same refresh cookie the password login sets.
        let max_age = tokens::SESSION_DAYS * 24 * 60 * 60;
        let cookie = HeaderValue::from_str(&cookies::refresh_cookie(&refresh_token, max_age))
            .map_err(|_| ApiError::Internal("could not build cookie".to_string()))?;
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);

        tracing::info!("user {} logged in via OAuth provider {}", user.id, provider);

        Ok(response)
    }

    // ------------------------------------------------------------
    // Provider user-info fetching
    // ------------------------------------------------------------

    struct ProviderUser {
        account_id: String,
        email: Option<String>,
        username_hint: Option<String>,
        first_name: Option<String>,
        last_name: Option<String>,
        image: Option<String>,
    }

    async fn fetch_provider_user(
        state: &AppState,
        provider: &str,
        access_token: &str,
    ) -> Result<ProviderUser, String> {
        match provider {
            "google" => fetch_google_user(state, access_token).await,
            "github" => fetch_github_user(state, access_token).await,
            other => Err(format!("unsupported provider: {other}")),
        }
    }

    async fn fetch_google_user(
        state: &AppState,
        access_token: &str,
    ) -> Result<ProviderUser, String> {
        #[derive(Deserialize)]
        struct GoogleUser {
            sub: String,
            email: Option<String>,
            email_verified: Option<bool>,
            name: Option<String>,
            given_name: Option<String>,
            family_name: Option<String>,
            picture: Option<String>,
        }

        let res = state
            .oauth
            .http
            .get("https://openidconnect.googleapis.com/v1/userinfo")
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| e.to_string())?;

        if !res.status().is_success() {
            return Err(format!("google userinfo returned {}", res.status()));
        }

        let u: GoogleUser = res.json().await.map_err(|e| e.to_string())?;

        Ok(ProviderUser {
            account_id: u.sub,
            email: u.email,
            username_hint: u.name.clone(),
            first_name: u.given_name,
            last_name: u.family_name,
            image: u.picture,
        })
    }

    async fn fetch_github_user(
        state: &AppState,
        access_token: &str,
    ) -> Result<ProviderUser, String> {
        #[derive(Deserialize)]
        struct GithubUser {
            id: i64,
            login: String,
            name: Option<String>,
            email: Option<String>,
            avatar_url: Option<String>,
        }

        let res = state
            .oauth
            .http
            .get("https://api.github.com/user")
            .bearer_auth(access_token)
            .header(USER_AGENT, "kivo-server")
            .send()
            .await
            .map_err(|e| e.to_string())?;

        if !res.status().is_success() {
            return Err(format!("github user returned {}", res.status()));
        }

        let u: GithubUser = res.json().await.map_err(|e| e.to_string())?;

        // GitHub may not expose the email on /user. Fetch /user/emails
        // and pick the primary verified one.
        let email = if u.email.clone().is_some() {
            u.email.clone()
        } else {
            #[derive(Deserialize)]
            struct GithubEmail {
                email: String,
                primary: bool,
                verified: bool,
            }

            let emails_res = state
                .oauth
                .http
                .get("https://api.github.com/user/emails")
                .bearer_auth(access_token)
                .header(USER_AGENT, "kivo-server")
                .send()
                .await
                .map_err(|e| e.to_string())?;

            if emails_res.status().is_success() {
                let emails: Vec<GithubEmail> =
                    emails_res.json().await.map_err(|e| e.to_string())?;
                emails
                    .into_iter()
                    .find(|e| e.primary && e.verified)
                    .map(|e| e.email)
            } else {
                None
            }
        };

        let (first_name, last_name) = split_name(u.name.as_deref());

        Ok(ProviderUser {
            account_id: u.id.to_string(),
            email,
            username_hint: Some(u.login),
            first_name,
            last_name,
            image: u.avatar_url,
        })
    }

    fn split_name(name: Option<&str>) -> (Option<String>, Option<String>) {
        match name {
            None => (None, None),
            Some(n) => {
                let mut parts = n.splitn(2, ' ');
                let first = parts.next().map(str::to_string);
                let last = parts.next().map(str::to_string);
                (first, last)
            }
        }
    }

    // ------------------------------------------------------------
    // User resolution / creation
    // ------------------------------------------------------------

    async fn resolve_user(
        state: &AppState,
        provider: &str,
        info: &ProviderUser,
        email: &str,
    ) -> Result<db::users::User, ApiError> {
        // 1. Existing OAuth account?
        if let Some(account) =
            db::accounts::find_by_provider(&state.db, provider, &info.account_id).await?
        {
            let user = db::users::find_by_id(&state.db, account.user_id)
                .await?
                .ok_or_else(|| ApiError::NotFound)?;
            if user.is_banned() {
                return Err(ApiError::Forbidden(
                    "this account has been suspended".to_string(),
                ));
            }
            return Ok(user);
        }

        // 2. Existing user with this email?
        if let Some(user) = db::users::find_by_email(&state.db, email).await? {
            if user.is_banned() {
                return Err(ApiError::Forbidden(
                    "this account has been suspended".to_string(),
                ));
            }
            // Link the OAuth account to the existing user.
            db::accounts::link_existing_user(&state.db, user.id, provider, &info.account_id)
                .await?;
            tracing::info!(
                "linked OAuth {} account to existing user {}",
                provider,
                user.id
            );
            return Ok(user);
        }

        // 3. Create a new user + OAuth account.
        let base = info
            .username_hint
            .clone()
            .or_else(|| email.split('@').next().map(str::to_string))
            .unwrap_or_else(|| "user".to_string());

        let username = unique_username(&state.db, &base).await?;

        let new_user = db::users::NewOAuthUser {
            username: &username,
            nickname: info.username_hint.as_deref(),
            first_name: info.first_name.as_deref(),
            last_name: info.last_name.as_deref(),
            email: Some(email),
            email_verified: true,
            image: info.image.as_deref(),
        };

        let user =
            db::users::create_with_oauth(&state.db, new_user, provider, &info.account_id).await?;

        // New username — add to the bloom filter.
        state.username_bloom.insert(&user.username);

        tracing::info!("created user {} via OAuth provider {}", user.id, provider);
        Ok(user)
    }

    async fn unique_username(pool: &sqlx::PgPool, base: &str) -> Result<String, sqlx::Error> {
        let mut candidate: String = base
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .flat_map(|c| c.to_lowercase())
            .take(24)
            .collect();

        if candidate.len() < 3 {
            candidate.push_str("user");
        }

        // Treat reserved the same as taken — both fall through to the suffix
        // loop, which produces `admin1a2b`-style variants that are not reserved.
        if !crate::validation::is_reserved_username(&candidate)
            && !db::users::username_exists(pool, &candidate).await?
        {
            return Ok(candidate);
        }

        for _ in 0..5 {
            let suffix = Uuid::new_v4().simple().to_string();
            let candidate = format!("{}{}", &candidate[..candidate.len().min(25)], &suffix[..4]);
            if !crate::validation::is_reserved_username(&candidate)
                && !db::users::username_exists(pool, &candidate).await?
            {
                return Ok(candidate);
            }
        }

        Err(sqlx::Error::Protocol(
            "could not generate a unique username".to_string(),
        ))
    }
}
