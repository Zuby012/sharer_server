//! How it works: a limit is an EXTRACTOR. Add one of the aliases below
//! (LoginLimit, RegisterLimit, ...) as a parameter of a handler, BEFORE the
//! body extractor, and every call to that handler counts against the caller's
//! IP address. Each alias has its own bucket per IP.
//!
//! Environment variables:
//!   PROXY_SECRET        a long random secret (32+ characters) shared ONLY with
//!                       your Nuxt server. When a request carries it in the
//!                       `x-proxy-secret` header, the address in `x-real-ip` is
//!                       believed, because only your Nuxt server could have sent
//!                       both. Without the secret, `x-real-ip` is ignored: any
//!                       client could have written it.
//!   TRUSTED_PROXY_HOPS  for requests that do NOT come from Nuxt (a mobile app
//!                       calling the API directly): how many proxies sit between
//!                       the internet and this server and append to
//!                       X-Forwarded-For. 0 (default) = ignore forwarded headers
//!                       and use the connection's own address. Set it EXACTLY:
//!                       too low picks a proxy's address (everyone shares one
//!                       limit), too high lands in the part a client can forge.

use crate::{error::ApiError, state::AppState};
use axum::{
    extract::{ConnectInfo, FromRef, FromRequestParts, Request},
    http::{StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_limit::{
    Key, LimitPerMinute, LimitState, SlidingWindowLimit, SlidingWindowPolicy, StorageKey,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::OnceLock,
};

// =====================================================================
// 1. Finding the real client IP
// =====================================================================

/// The caller's IP address.
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

/// The caller's IP address, when it can be identified, but never fails.
/// Use it in handlers that should still work when the address is unknown
pub struct OptionalClientIp(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for OptionalClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let ip = ClientIp::from_request_parts(parts, state)
            .await
            .ok()
            .map(|c| c.0);
        Ok(OptionalClientIp(ip))
    }
}

fn trusted_hops() -> usize {
    static HOPS: OnceLock<usize> = OnceLock::new();
    *HOPS.get_or_init(|| {
        std::env::var("TRUSTED_PROXY_HOPS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    })
}

/// The secret that only your Nuxt server knows (PROXY_SECRET, 32+ characters).
fn proxy_secret() -> Option<&'static str> {
    static SECRET: OnceLock<Option<String>> = OnceLock::new();
    SECRET
        .get_or_init(|| {
            let secret = std::env::var("PROXY_SECRET").ok()?;
            let secret = secret.trim().to_string();
            if secret.len() < 32 {
                tracing::warn!("PROXY_SECRET is shorter than 32 characters and is being ignored");
                return None;
            }
            Some(secret)
        })
        .as_deref()
}

/// True when the request carries the correct secret, which proves it came from
/// your own Nuxt server and not straight from a client.
fn from_trusted_proxy(parts: &Parts) -> bool {
    let Some(secret) = proxy_secret() else {
        return false;
    };
    let Some(sent) = parts.headers.get("x-proxy-secret") else {
        return false;
    };

    let proven = sent
        .to_str()
        .is_ok_and(|s| crate::otp_code::constant_time_eq(s, secret));

    if !proven {
        tracing::warn!("request with a wrong x-proxy-secret header");
    }
    proven
}

fn peer_ip(parts: &Parts) -> Option<IpAddr> {
    parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
}

/// X-Real-IP holds one address. It is ONLY used after the shared secret has
/// been verified: platforms often pass this header through untouched, so
/// without that proof any client could have written it.
fn real_ip_header(parts: &Parts) -> Option<IpAddr> {
    parts
        .headers
        .get("x-real-ip")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// X-Forwarded-For looks like "client, proxy1, proxy2". Every trusted proxy
/// appends the address it received the request from, so the entries on the
/// RIGHT were added by your proxies and can be believed. The entries on the
/// LEFT can be forged by the client, so the first entry must never be used.
///
/// With `hops` trusted proxies appending, the real client is the entry
/// `hops` places from the end (hops = 1 -> the last entry).
fn forwarded_for(parts: &Parts, hops: usize) -> Option<IpAddr> {
    let list: Vec<IpAddr> = parts
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(','))
        .filter_map(|entry| entry.trim().parse::<IpAddr>().ok())
        .collect();

    list.len()
        .checked_sub(hops)
        .and_then(|index| list.get(index))
        .copied()
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        // 1. our own Nuxt server vouches for the address it forwards
        let vouched = if from_trusted_proxy(parts) {
            real_ip_header(parts)
        } else {
            None
        };

        // 2. otherwise believe only the X-Forwarded-For entries that our own
        //    platform proxies appended (counted from the right)
        let hops = trusted_hops();
        let by_hops = if hops > 0 {
            forwarded_for(parts, hops)
        } else {
            None
        };

        // 3. last resort: the connection's own address
        vouched
            .or(by_hops)
            .or_else(|| peer_ip(parts))
            .map(ClientIp)
            .ok_or_else(|| ApiError::Internal("could not identify client".to_string()))
    }
}

// =====================================================================
// 2. The limit key: one bucket per IP address, per TAG
// =====================================================================

/// `TAG` keeps the limits of different routes apart: the same person has a
/// separate allowance for login, for register, and so on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IpKey<const TAG: u8>(pub IpAddr);

impl<const TAG: u8> Key for IpKey<TAG> {
    type Extractor = ClientIp;

    fn from_extractor(extractor: &ClientIp) -> Self {
        Self(extractor.0)
    }
}

impl<const TAG: u8> StorageKey for IpKey<TAG> {
    fn storage_key(&self) -> String {
        format!("{TAG}:{}", self.0)
    }
}

// =====================================================================
// 3. The limits. Add one as a handler parameter, before the body extractor:
//        pub async fn login_user(_limit: LoginLimit, ...)
//    Each is a token bucket: the number is the burst size, and the bucket
//    refills at that many requests per minute. Tune the numbers freely.
// =====================================================================

pub type LoginLimit = SlidingWindowLimit<5, 60_000, IpKey<1>>;
pub type RegisterLimit = SlidingWindowLimit<5, 300_000, IpKey<2>>;
pub type RefreshLimit = LimitPerMinute<10, IpKey<3>>;
pub type OtpLimit = SlidingWindowLimit<3, 600_000, IpKey<4>>;
pub type LogoutLimit = LimitPerMinute<10, IpKey<5>>;
pub type SearchLimit = LimitPerMinute<60, IpKey<6>>;
pub type CheckUsernameLimit = LimitPerMinute<30, IpKey<7>>;

// All the limits share one in-memory store (kept in AppState). The TAG in
// each key keeps their counters separate.
impl<const TAG: u8> FromRef<AppState> for LimitState<IpKey<TAG>> {
    fn from_ref(state: &AppState) -> Self {
        LimitState::new(state.rate_limits.clone())
    }
}

impl<const TAG: u8> FromRef<AppState> for LimitState<IpKey<TAG>, SlidingWindowPolicy> {
    fn from_ref(state: &AppState) -> Self {
        LimitState::new(state.rate_limits.clone())
    }
}

// =====================================================================
// 4. Make the 429 answer look like your other errors
// =====================================================================

/// axum-limit answers with the plain text "Rate limit exceeded." This
/// middleware turns that into your JSON error and keeps the Retry-After header.
/// Apply it as the outermost layer.
pub async fn limit_response_as_json(req: Request, next: Next) -> Response {
    let response = next.run(req).await;

    let is_plain_429 = response.status() == StatusCode::TOO_MANY_REQUESTS
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/plain"));

    if !is_plain_429 {
        return response; // everything else, including your own JSON 429s, passes untouched
    }

    let retry_after = response.headers().get(header::RETRY_AFTER).cloned();
    let message = match retry_after.as_ref().and_then(|v| v.to_str().ok()) {
        Some(seconds) => format!("Too many attempts. Please try again in {seconds} seconds."),
        None => "Too many attempts. Please try again later.".to_string(),
    };

    let mut json = ApiError::TooManyRequests(message).into_response();
    if let Some(value) = retry_after {
        json.headers_mut().insert(header::RETRY_AFTER, value);
    }
    json
}
