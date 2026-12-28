# Kivo Server

Backend for the Kivo messaging app: HTTP API, Socket.IO realtime layer, PostgreSQL persistence. Written in Rust with Axum and socketioxide.

---

## Table of contents

- [Overview](#overview)
- [Requirements](#requirements)
- [Environment variables](#environment-variables)
- [Local development](#local-development)
- [Deployment](#deployment)
- [Project layout](#project-layout)
- [Tech stack (crates)](#tech-stack-crates)
- [Database schema](#database-schema)
- [Database queries by module](#database-queries-by-module)
- [HTTP API](#http-api)
- [Socket.IO reference](#socketio-reference)
- [Background jobs](#background-jobs)
- [Error format](#error-format)
- [Known limitations & deferred features](#known-limitations--deferred-features)

---

## Overview

Kivo Server provides:

- **Auth** — email/phone + password registration and login, JWT access tokens (15 min) + refresh tokens (30 days) in HttpOnly cookies, rotation with replay detection, OAuth via Google and GitHub, email OTP verification, username availability check.
- **Users** — own profile, public profile with follow stats, search, public key storage (for future E2E).
- **Follow graph** — follow/unfollow, follower/following lists with cursor pagination.
- **Messaging** — direct messages over Socket.IO, offline message queue with sync endpoint, delivered/viewed status tracking, ephemeral voice notes.
- **Presence** — online/offline broadcasting with a 3-minute grace period, per-user subscriptions.
- **Signaling** — typing indicators, call signals (cancel/reject/end/switch-video/switch-audio).
- **TURN** — Cloudflare Calls TURN credential minting.
- **Housekeeping** — hourly purge of expired sessions, verifications, deleted users, and voice-note routing entries.

---

## Requirements

- **Rust** — 1.99.1 (edition 2024)
- **PostgreSQL** — 14+ (`gen_random_uuid()` is built-in from PG13)
- **sqlx-cli** for running migrations and preparing the offline cache

```bash
cargo install sqlx-cli --no-default-features --features rustls,postgres
```

---

## Environment variables

### Required

| Variable              | Purpose                                                                                                               |
| --------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `DATABASE_URL`        | PostgreSQL connection string. Used at runtime **and** compile time (by the `sqlx::query!` macros).                    |
| `JWT_SECRET`          | HMAC secret for signing JWT access tokens. **Must be ≥ 32 characters** — the app asserts this on startup.             |
| `BREVO_API_KEY`       | Brevo transactional email API key (starts with `xkeysib-`).                                                           |
| `EMAIL_FROM`          | Sender address. Must be a verified sender in Brevo. `"Kivo <no-reply@kivo.example>"` also works.                      |
| `TURN_KEY_ID`         | Cloudflare Calls TURN key UID (used by `/api/turn-credentials`).                                                      |
| `TURN_KEY_API_TOKEN`  | Cloudflare Calls TURN key secret (shown once on creation).                                                            |
| `FRONTEND_URL`        | Origin the browser lands on after a successful OAuth callback. Used for the redirect URL.                             |
| `OAUTH_REDIRECT_BASE` | Origin the OAuth provider redirects the browser back to. Must match what is registered in the Google/GitHub consoles. |

### Recommended

| Variable                 | Default                 | Purpose                                                                                                                                                                 |
| ------------------------ | ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `PORT`                   | `8080`                  | Port to bind. **Set automatically on Render** — leave unset locally.                                                                                                    |
| `EMAIL_FROM_NAME`        | `Kivo`                  | Display name for outgoing emails.                                                                                                                                       |
| `PROXY_SECRET`           | —                       | Shared secret with your Nuxt server (≥ 32 chars). When a request carries `x-proxy-secret: <PROXY_SECRET>`, `x-real-ip` is trusted as the client IP.                     |
| `TRUSTED_PROXY_HOPS`     | `0`                     | Number of proxies that append to `X-Forwarded-For` on requests that did **not** come through the trusted proxy. `0` = ignore forwarded headers, use connection address. |
| `ORIGINS_URL`            | `http://localhost:3000` | Comma-separated list of CORS-allowed origins. **No trailing slashes.**                                                                                                  |
| `SOCKET_ALLOWED_ORIGINS` | `http://localhost:3000` | Comma-separated list of origins allowed to open a Socket.IO connection. **No trailing slashes.**                                                                        |
| `OAUTH_COOKIE_SECURE`    | `true`                  | Set to `false` only for local HTTP development.                                                                                                                         |
| `SQLX_OFFLINE`           | —                       | Set to `true` in CI/build environments without a `DATABASE_URL`. Requires the committed `.sqlx/` cache.                                                                 |

### OAuth (optional — set per provider you want to enable)

| Variable                     | Purpose                        |
| ---------------------------- | ------------------------------ |
| `OAUTH_GOOGLE_CLIENT_ID`     | Google OAuth client ID         |
| `OAUTH_GOOGLE_CLIENT_SECRET` | Google OAuth client secret     |
| `OAUTH_GITHUB_CLIENT_ID`     | GitHub OAuth App client ID     |
| `OAUTH_GITHUB_CLIENT_SECRET` | GitHub OAuth App client secret |

A provider's button should only appear in the frontend if both its env vars are set. Hitting `/api/auth/oauth/{provider}` for an unconfigured provider returns `400 unknown OAuth provider`.

### Not implemented

- `OAUTH_APPLE_*` — Apple OAuth was not implemented (requires a paid Apple Developer Program membership).

---

## Local development

```bash
# 1. Create your .env with the variables above
cp .env.example .env
# edit .env → fill DATABASE_URL, JWT_SECRET, BREVO_API_KEY, ...

# 2. Bring up a local Postgres (Docker example)
docker run --name kivo-pg -e POSTGRES_PASSWORD=dev -p 5432:5432 -d postgres:16

# 3. Run migrations against the local DB
cargo sqlx migrate run

# 4. Generate / refresh the offline sqlx cache (required for Render builds)
cargo sqlx prepare

# 5. Run
cargo run
```

The server logs one line per request (method, path, status, latency) via `tower_http::trace::TraceLayer`, plus `INFO` logs for auth events, follow changes, message sends, OAuth logins, purge runs, and socket connect/disconnect.

### Testing without a real email provider

`BREVO_API_KEY` is only used by `/api/otp/request`. For local testing, point `BREVO_API_KEY` at any throwaway value — sends log a 401 from Brevo and return `500`, but everything else (registration, login, sockets) works.

---

## Deployment

### Render

1. **Create the service** as a Rust web service.
2. **Build command** — leave the default `cargo build --release`. `SQLX_OFFLINE=true` must be set as an environment variable so the `sqlx::query!` macros read from the committed `.sqlx/` cache instead of connecting to the DB at build time.
3. **Environment variables** — add all required and recommended vars from the tables above. **`PORT` is injected automatically** — do not set it manually.
4. **Migrations** — the app runs `sqlx::migrate!().run()` on startup in `src/db.rs::connect`. The first boot after a deploy applies pending migrations. The **compile-time `.sqlx/` cache must be regenerated and committed** whenever a new `query!` / `query_as!` macro is added — otherwise the Render build fails with `column "..." does not exist`.

### Before every push

```bash
cargo check                          # must be clean
cargo sqlx prepare                   # regenerates .sqlx/
git add .sqlx migrations/ src/       # commit together
SQLX_OFFLINE=true cargo check        # simulate the Render build
```

`SQLX_OFFLINE=true cargo check` locally is the exact check Render runs. If it fails locally, the Render build will fail.

### CORS / Origin notes

- `ORIGINS_URL` and `SOCKET_ALLOWED_ORIGINS` values are **origins** — scheme + host + optional port — **never a path**:
  - ✅ `https://kivo.amahblaise0.workers.dev`
  - ❌ `https://kivo.amahblaise0.workers.dev/` (trailing slash will not match)
- Comma-separated, no spaces required.
- If Nuxt is proxying `/api/*` to Axum, the browser's CORS check is against the **Nuxt origin**, not Axum. Set `ORIGINS_URL` to that same Nuxt origin so socket-origin checks and any direct fetches work.

### Cloudflare Worker proxy notes

If you reverse-proxy Axum through a Cloudflare Worker, **do not reconstruct the upstream `Response` for WebSocket upgrade requests**. `new Response(body, { status: 101 })` throws — status codes must be 200–599. The 101 upgrade must be forwarded untouched:

```js
const upstream = await fetch(request);
if (upstream.status === 101 || upstream.webSocket) {
  return upstream; // forward untouched
}
return new Response(upstream.body, {
  status: upstream.status,
  headers: upstream.headers, // includes Set-Cookie on 302/2xx
});
```

The same rule applies for OAuth: `Set-Cookie` on the `/api/auth/oauth/*` responses must survive the proxy hop.

---

## Project layout

```
├── build.rs                       # sqlx migration rerun-if-changed
├── Cargo.toml
├── migrations/                    # SQL migrations (sqlx)
│   ├── 20261129120000_init_schema.sql
│   ├── 20261202154858_make_names_optional.sql
│   ├── 20261204124403_banning.sql
│   ├── 20261206090341_refresh.sql
│   ├── 20261210212942_session_rotated_at.sql
│   ├── 20261212000000_groups.sql           # applied, tables unused
│   ├── 20261215000000_messages.sql
│   ├── 20261216000000_message_status.sql
│   ├── 20261217000000_public_keys.sql
│   └── 20261218000000_follows.sql
├── src/
│   ├── main.rs                    # bootstrap, router, layers, socket layer
│   ├── state.rs                   # AppState (db pool, jwt, http client, online map, ...)
│   ├── error.rs                   # ApiError → JSON { "error": "..." }
│   ├── apis.rs                    # router assembly
│   ├── auth_middleware.rs         # require_auth (JWT + active session check)
│   ├── cookies.rs                 # refresh cookie build/read/clear
│   ├── db.rs                      # PgPool, migrate
│   ├── email.rs                   # Brevo email client
│   ├── extractors.rs              # AppJson, AppPath, AppQuery → ApiError
│   ├── otp_code.rs                # 6-digit code gen, hashing, constant-time eq
│   ├── rate_limit.rs              # axum-limit keys + real-IP extraction
│   ├── socket.rs                  # socketioxide handlers, emit helpers
│   ├── tokens.rs                  # JWT encode/decode, refresh token gen/hash
│   ├── validation.rs              # username, password, email, phone, name, ...
│   ├── oauth.rs                   # OAuth2 flow (Google, GitHub)
│   ├── purge.rs                   # hourly cleanup job
│   ├── db/
│   │   ├── users.rs
│   │   ├── sessions.rs
│   │   ├── verifications.rs
│   │   ├── accounts.rs
│   │   ├── messages.rs
│   │   ├── message_status.rs
│   │   ├── public_keys.rs
│   │   └── follows.rs
│   └── apis/
│       ├── auths/                 # /api/auth
│       ├── otp/                   # /api/otp
│       ├── user/                  # /api/user
│       ├── follow/                # /api/follow
│       ├── messages/              # /api/messages
│       ├── turn/                  # /api/turn-credentials
│       └── health/                # /health
└── .sqlx/                         # committed offline cache
```

---

## Tech stack (crates)

| Crate                                  | Version     | Purpose                                                                                            |
| -------------------------------------- | ----------- | -------------------------------------------------------------------------------------------------- |
| `argon2`                               | 0.5         | Password hashing. `Argon2::default()` (id, v19, m=19456, t=2, p=1). Offloaded to `spawn_blocking`. |
| `axum`                                 | 0.8         | HTTP framework, path syntax `{id}`.                                                                |
| `axum-limit`                           | 0.1         | Per-IP rate limiting (sliding window + token bucket).                                              |
| `chrono`                               | 0.4         | Timestamps; `DateTime<Utc>`, `NaiveDate`.                                                          |
| `dotenvy`                              | 0.15        | `.env` loading — silently skipped on Render.                                                       |
| `email_address`                        | 0.2         | Email format validation.                                                                           |
| `jsonwebtoken`                         | 9           | JWT (HS256) encode/decode.                                                                         |
| `rand_core`                            | 0.6         | `OsRng` for OTP codes, refresh tokens, password salts.                                             |
| `reqwest`                              | 0.13        | HTTP client (Brevo, Cloudflare TURN, OAuth userinfo, GitHub email list).                           |
| `serde` / `serde_json` / `serde_bytes` | 1           | Serialization. `serde_bytes` used for binary voice-note `data`.                                    |
| `sha2`                                 | 0.11        | SHA-256 for refresh token and OTP hashing.                                                         |
| `socketioxide`                         | 0.18        | Socket.IO server. Features: `state`, `extensions`.                                                 |
| `sqlx`                                 | 0.9         | PostgreSQL, compile-time checked queries, `migrate!`.                                              |
| `thiserror`                            | 2           | `ApiError` enum.                                                                                   |
| `tokio`                                | 1           | Async runtime, `spawn_blocking`, `interval`, `sleep`.                                              |
| `tower-http`                           | 0.6         | `TraceLayer` (per-request logs), `CorsLayer`.                                                      |
| `tower-sessions`                       | 0.14        | OAuth handshake state only (`state`, PKCE verifier, nonce).                                        |
| `tracing` / `tracing-subscriber`       | 0.1 / 0.3   | Structured logging.                                                                                |
| `uuid`                                 | 1.29.3      | UUIDs; feature `v4` required for `Uuid::new_v4()`.                                                 |
| `oauth2`                               | 5           | Authorization-code + PKCE flow for Google and GitHub.                                              |
| `oauth2-reqwest`                       | 0.1.0-alpha | `AsyncHttpClient` adapter bridging `oauth2` and `reqwest` 0.13.                                    |

---

## Database schema

Applied by migrations in order. Tables marked **unused** exist but their application code was removed (migration cannot be dropped without breaking future migrations).

### `users`

| Column                                    | Type                        | Notes                                                        |
| ----------------------------------------- | --------------------------- | ------------------------------------------------------------ |
| `id`                                      | UUID PK                     | `gen_random_uuid()`                                          |
| `username`                                | TEXT NOT NULL               | lowercase, unique among active users                         |
| `nickname`, `first_name`, `last_name`     | TEXT nullable               | `first_name`/`last_name` became optional in `20261202154858` |
| `email`                                   | TEXT nullable               | lowercase, unique among active users                         |
| `phone`                                   | TEXT nullable               | E.164 (`+2348012345678`), unique among active users          |
| `email_verified`, `phone_verified`        | BOOLEAN                     | default `false`                                              |
| `date_of_birth`                           | DATE nullable               |                                                              |
| `image`                                   | TEXT nullable               |                                                              |
| `bio`, `about`                            | TEXT nullable               | added in `20261218000000_follows.sql`                        |
| `deleted_at`                              | TIMESTAMPTZ nullable        | soft-delete marker                                           |
| `banned_at`, `banned_until`, `ban_reason` | TIMESTAMPTZ / TEXT nullable | `banned_until = NULL` → permanent ban                        |
| `created_at`, `updated_at`                | TIMESTAMPTZ                 | `updated_at` via `set_updated_at()` trigger                  |

**Constraints** — `username = lower(username)`, `email = lower(email)`, `phone IS NOT NULL OR email IS NOT NULL`. Unique indexes are partial (`WHERE deleted_at IS NULL`) — a soft-deleted user's username/email/phone can be reused.

### `accounts`

One row per way a user can sign in.

| Column                                                               | Notes                                                        |
| -------------------------------------------------------------------- | ------------------------------------------------------------ |
| `id` UUID PK                                                         |                                                              |
| `user_id` UUID FK → users                                            | CASCADE                                                      |
| `provider_id` TEXT                                                   | `'credential'`, `'google'`, `'github'`                       |
| `account_id` TEXT                                                    | provider's user id; for `'credential'` it is `user_id::text` |
| `password_hash` TEXT                                                 | Argon2, only for `'credential'`                              |
| `access_token`, `refresh_token`, `id_token`, `*_expires_at`, `scope` | OAuth tokens                                                 |
| `created_at`, `updated_at`                                           |                                                              |

**Uniqueness** — `UNIQUE (provider_id, account_id)` (one local user per provider identity); `UNIQUE (user_id, provider_id)` (a user can link only one account per provider). **CHECK** — `'credential'` rows must have a `password_hash`.

### `sessions`

One row per logged-in device.

| Column                                    | Notes                                            |
| ----------------------------------------- | ------------------------------------------------ |
| `id` UUID PK                              | referenced in the JWT as `sid`                   |
| `user_id` UUID FK → users                 | CASCADE                                          |
| `token_hash` TEXT UNIQUE                  | SHA-256 of the refresh token (never the token)   |
| `previous_token_hash` TEXT                | set during rotation, for replay detection        |
| `rotated_at` TIMESTAMPTZ                  | when the current token was minted                |
| `device_name`, `ip_address`, `user_agent` | client-supplied / captured at login              |
| `expires_at`                              | 30 days from creation or last rotation           |
| `revoked_at`                              | NULL = active; set on logout or replay detection |
| `created_at`, `updated_at`                |                                                  |

### `verifications`

Email OTP and (future) password-reset codes.

| Column            | Notes                                                  |
| ----------------- | ------------------------------------------------------ |
| `id` UUID PK      |                                                        |
| `identifier` TEXT | the email or phone being verified                      |
| `purpose` TEXT    | `'verify_email'`, `'verify_phone'`, `'password_reset'` |
| `code_hash` TEXT  | HMAC-SHA256 of `otp:secret:identifier:purpose:code`    |
| `attempts` INT    | default `0`, incremented **before** the comparison     |
| `expires_at`      | 10 minutes from creation                               |
| `used_at`         | set when consumed                                      |

### `follows`

| Column                              | Notes                        |
| ----------------------------------- | ---------------------------- |
| `follower_id` UUID FK → users       | CASCADE                      |
| `followee_id` UUID FK → users       | CASCADE                      |
| `created_at`                        |                              |
| **PK** `(follower_id, followee_id)` | one follow per pair          |
| **CHECK**                           | `follower_id <> followee_id` |

Two indexes for counting followers and following.

### `messages`

Offline body storage.

| Column                                  | Notes                                                                                                                                       |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `id` TEXT PK                            | client-generated UUID-as-string; `ON CONFLICT DO NOTHING` makes sender retries idempotent                                                   |
| `kind` TEXT                             | `'direct'` or `'group'` (group feature currently disabled)                                                                                  |
| `sender_id` UUID FK → users             | CASCADE                                                                                                                                     |
| `recipient_id` UUID nullable FK → users | populated for `kind = 'direct'`                                                                                                             |
| `group_id` UUID nullable FK → groups    | populated for `kind = 'group'` (unused)                                                                                                     |
| `body` TEXT                             | message body (empty when a voice note)                                                                                                      |
| `image_url` TEXT nullable               |                                                                                                                                             |
| `created_at`                            |                                                                                                                                             |
| `expires_at`                            | `now() + 30 days` — purged by the hourly job                                                                                                |
| **CHECK**                               | `(kind = 'direct' AND recipient_id IS NOT NULL AND group_id IS NULL) OR (kind = 'group' AND group_id IS NOT NULL AND recipient_id IS NULL)` |

**Sync behavior** — `GET /api/messages` **deletes** the `messages` rows it returns. This is the offline queue: once a recipient successfully fetched them, they are gone.

### `message_status`

Status tracking for every **direct** message, whether or not the body was stored.

| Column                                      | Notes                                                                                                                            |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `id` TEXT PK                                | same id as the corresponding `messages.id` (or the id generated by the sender for online messages that never entered `messages`) |
| `sender_id`, `recipient_id` UUID FK → users | CASCADE                                                                                                                          |
| `status` TEXT                               | `'sent'`, `'delivered'`, `'viewed'` — enforced monotonic via SQL conditions                                                      |
| `created_at`, `updated_at`                  | `updated_at` via trigger                                                                                                         |
| `expires_at`                                | 30 days                                                                                                                          |
| **CHECK**                                   | `sender_id <> recipient_id`                                                                                                      |

`GET /api/messages` returns `status_updates` from this table and **deletes** rows whose status is `'viewed'`. `'sent'` and `'delivered'` rows stay so later acks can still transition them.

### `user_public_keys`

| Column                       | Notes                                               |
| ---------------------------- | --------------------------------------------------- |
| `user_id` UUID PK FK → users | CASCADE                                             |
| `public_key` TEXT            | opaque base64 string uploaded by the client         |
| `key_type` TEXT              | default `'x25519'`; client may supply e.g. `'p256'` |
| `created_at`, `updated_at`   |                                                     |

### `groups` and `group_members` — **UNUSED**

Tables exist from `20261212000000_groups.sql`; the group feature was removed from the code. No endpoint or socket event writes to or reads from them. **Do not drop the migration** — new databases replay the history and would fail on the `messages` migration if `groups` did not exist (foreign key).

---

## Database queries by module

Queries are declared with `sqlx::query!` / `sqlx::query_as!` / `sqlx::query_scalar!`. The `.sqlx/` cache must be regenerated (`cargo sqlx prepare`) whenever a query is added or changed.

### `db/users.rs`

| Function                                           | SQL summary                                                                                                                                                                                             |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `create_with_password`                             | `INSERT INTO users (...)` + `INSERT INTO accounts (user_id, provider_id='credential', account_id=user_id::text, password_hash)` in one transaction                                                      |
| `create_with_oauth`                                | `INSERT INTO users (...)` + `INSERT INTO accounts (user_id, provider_id, account_id)` in one transaction                                                                                                |
| `find_credential(identifier, phone_candidate)`     | `SELECT u.id, a.password_hash, u.banned_at, u.banned_until FROM users u JOIN accounts a ... WHERE u.deleted_at IS NULL AND (u.username = $1 OR u.email = $1 OR u.phone = COALESCE($2::text, $1::text))` |
| `find_by_id(id)`                                   | active user (deleted_at IS NULL) by id                                                                                                                                                                  |
| `find_by_email(email)`                             | active user by email                                                                                                                                                                                    |
| `username_exists(username)`                        | `SELECT EXISTS(SELECT 1 FROM users WHERE username = $1 AND deleted_at IS NULL)`                                                                                                                         |
| `find_public_profile(id)`                          | active + not-banned user, columns: id, username, nickname, first_name, last_name, image, bio, about, created_at                                                                                         |
| `search(username_pattern, phone_candidate, limit)` | active + not-banned users, `username ILIKE $1 ESCAPE '\' OR ($2 IS NOT NULL AND phone = $2)`, ordered by username, limit 20                                                                             |

### `db/sessions.rs`

| Function                                     | SQL summary                                                                                                                                                                                                                                                                         |
| -------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `create`                                     | `INSERT INTO sessions (user_id, token_hash, device_name, user_agent, ip_address, expires_at)`                                                                                                                                                                                       |
| `rotate(old_hash, new_hash, new_expires_at)` | `UPDATE sessions SET previous_token_hash = token_hash, token_hash = $2, expires_at = $3, rotated_at = now() FROM users u WHERE token_hash = $1 AND u.id = user_id AND u.deleted_at IS NULL AND user-not-banned AND revoked_at IS NULL AND expires_at > now() RETURNING id, user_id` |
| `find_recently_rotated(token_hash)`          | `SELECT id, user_id FROM sessions WHERE previous_token_hash = $1 AND rotated_at > now() - make_interval(secs => ROTATION_GRACE_SECS) AND revoked_at IS NULL AND expires_at > now() AND user-not-banned` — the "two tabs refreshing at once" tolerance (10 s)                        |
| `revoke_if_reused(token_hash)`               | `UPDATE sessions SET revoked_at = now() WHERE previous_token_hash = $1 AND revoked_at IS NULL AND (rotated_at IS NULL OR rotated_at <= now() - make_interval(secs => 10)) RETURNING user_id` — replay outside the grace window ⇒ revoke the session                                 |
| `revoke_by_token_hash(token_hash)`           | `UPDATE sessions SET revoked_at = now() WHERE (token_hash = $1 OR previous_token_hash = $1) AND revoked_at IS NULL`                                                                                                                                                                 |
| `find_active_by_token_hash(token_hash)`      | current token of an active session (for `/api/auth/access-token`)                                                                                                                                                                                                                   |
| `is_active(session_id, user_id)`             | `EXISTS` — called by `require_auth` on every protected request                                                                                                                                                                                                                      |

### `db/verifications.rs`

| Function                                                       | SQL                                                                                                                                                                                                           |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `recent_activity(identifier, purpose)`                         | returns `(seconds_since_last, sent_last_hour)` — used to enforce the 60 s cooldown and 5/hour cap                                                                                                             |
| `create`                                                       | in one transaction: `UPDATE verifications SET used_at = now() WHERE identifier = $1 AND purpose = $2 AND used_at IS NULL` (invalidate previous codes), then `INSERT INTO verifications (...)`                 |
| `delete(id)`                                                   | row delete — used when the email send fails                                                                                                                                                                   |
| `find_active(identifier, purpose)`                             | newest unused, unexpired code                                                                                                                                                                                 |
| `register_attempt(id, max_attempts)`                           | `UPDATE verifications SET attempts = attempts + 1 WHERE id = $1 AND used_at IS NULL AND attempts < $2 RETURNING attempts` — single UPDATE, race-safe                                                          |
| `complete_email_verification(verification_id, user_id, email)` | one transaction: mark code used, then `UPDATE users SET email_verified = TRUE WHERE id = $1 AND email = $2 AND deleted_at IS NULL`. Returns `false` if either update affected 0 rows (transaction rolls back) |

### `db/accounts.rs`

| Function                                               | SQL                                                                                     |
| ------------------------------------------------------ | --------------------------------------------------------------------------------------- |
| `find_by_provider(provider_id, account_id)`            | `SELECT user_id FROM accounts WHERE provider_id = $1 AND account_id = $2`               |
| `link_existing_user(user_id, provider_id, account_id)` | `INSERT INTO accounts (...) VALUES (...) ON CONFLICT (user_id, provider_id) DO NOTHING` |

### `db/messages.rs`

| Function                                                                           | SQL                                                                                                                                                                                                                                                                                                                  |
| ---------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `insert(id, kind, sender_id, recipient_id, group_id, body, image_url, created_at)` | `INSERT INTO messages (...) VALUES (...) ON CONFLICT (id) DO NOTHING`                                                                                                                                                                                                                                                |
| `fetch_since(user_id, since)`                                                      | `SELECT m.*, sender and group profile columns FROM messages m LEFT JOIN users u ... LEFT JOIN groups g ... WHERE m.created_at > $1 AND m.expires_at > now() AND ((m.kind = 'direct' AND m.recipient_id = $2) OR (m.kind = 'group' AND EXISTS (group_members… joined_at <= m.created_at))) ORDER BY m.created_at ASC` |
| `delete_delivered(ids, recipient_id)`                                              | `DELETE FROM messages WHERE id = ANY($1::text[]) AND recipient_id = $2 AND kind = 'direct'` — called right after `fetch_since` succeeds                                                                                                                                                                              |

### `db/message_status.rs`

| Function                                               | SQL                                                                                                                                                        |
| ------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `insert_sent(id, sender_id, recipient_id, created_at)` | `INSERT INTO message_status (id, sender_id, recipient_id, created_at) VALUES (...) ON CONFLICT DO NOTHING`                                                 |
| `mark_delivered(ids, recipient_id)`                    | `UPDATE message_status SET status = 'delivered' WHERE id = ANY($1::text[]) AND recipient_id = $2 AND status = 'sent' RETURNING id, sender_id`              |
| `mark_viewed(ids, recipient_id)`                       | `UPDATE message_status SET status = 'viewed' WHERE id = ANY($1::text[]) AND recipient_id = $2 AND status IN ('sent', 'delivered') RETURNING id, sender_id` |
| `fetch_outgoing_status_since(sender_id, since)`        | `SELECT id, status FROM message_status WHERE sender_id = $1 AND updated_at > $2 AND expires_at > now() ORDER BY updated_at ASC`                            |
| `delete_viewed(ids, sender_id)`                        | `DELETE FROM message_status WHERE id = ANY($1::text[]) AND sender_id = $2 AND status = 'viewed'`                                                           |

### `db/public_keys.rs`

| Function                                | SQL                                                                                                                                                                            |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `upsert(user_id, public_key, key_type)` | `INSERT INTO user_public_keys (user_id, public_key, key_type) VALUES (...) ON CONFLICT (user_id) DO UPDATE SET public_key = EXCLUDED.public_key, key_type = EXCLUDED.key_type` |
| `get(user_id)`                          | `SELECT user_id, public_key, key_type, updated_at FROM user_public_keys WHERE user_id = $1`                                                                                    |

### `db/follows.rs`

| Function                                              | SQL                                                                                                                                                                                                                                      |
| ----------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `follow(follower_id, followee_id)`                    | `INSERT INTO follows (...) VALUES (...) ON CONFLICT DO NOTHING RETURNING created_at` — `Some(created_at)` = fresh follow, `None` = idempotent retry                                                                                      |
| `unfollow(follower_id, followee_id)`                  | `DELETE FROM follows WHERE follower_id = $1 AND followee_id = $2`                                                                                                                                                                        |
| `followers_count(user_id)`                            | `SELECT COUNT(*) FROM follows WHERE followee_id = $1`                                                                                                                                                                                    |
| `following_count(user_id)`                            | `SELECT COUNT(*) FROM follows WHERE follower_id = $1`                                                                                                                                                                                    |
| `is_following(follower_id, followee_id)`              | `SELECT EXISTS(...)`                                                                                                                                                                                                                     |
| `list_followers(target_id, viewer_id, cursor, limit)` | `SELECT u.*, EXISTS(who viewer follows), f.created_at FROM follows f JOIN users u ON u.id = f.follower_id WHERE f.followee_id = $1 AND u.deleted_at IS NULL AND (cursor-checks) ORDER BY f.created_at DESC, f.follower_id DESC LIMIT $5` |
| `list_following(target_id, viewer_id, cursor, limit)` | symmetrical, `u.id = f.followee_id` and `f.follower_id = $1`                                                                                                                                                                             |

---

## HTTP API

All endpoints under `/api/*` except `/api/auth/*` and `/health` are behind `require_auth`. The middleware:

1. Reads `Authorization: Bearer <jwt>` — missing/invalid → `401 "missing access token"` / `"invalid access token"`.
2. Checks `exp` — `401 "access token expired"` (client should call `/api/auth/access-token` and retry).
3. Calls `db::sessions::is_active(claims.sid, claims.sub)` — makes logout and bans take effect immediately. `401 "session is no longer active"` (client should not retry).

### Health

```
GET /health
```

`200` with the plain string `Sharer server is running`.

### Auth — `/api/auth`

#### `POST /api/auth/register`

Rate-limited (`RegisterLimit`: 5 per 5 min per IP).

**Request**

```json
{
  "username": "zuby012",
  "password": "hunter2hunter2",
  "email": "zuby@example.com",
  "phone": "+2348012345678",
  "first_name": "Zuby",
  "last_name": "Z",
  "nickname": "Zuby",
  "date_of_birth": "1995-01-15"
}
```

`email` or `phone` — at least one required. `first_name`, `last_name`, `nickname`, `date_of_birth` are optional.

**Response `201`** — full `User` object:

```json
{
  "id": "…uuid…",
  "username": "zuby012",
  "nickname": "Zuby",
  "first_name": "Zuby",
  "last_name": "Z",
  "email": "zuby@example.com",
  "phone": "+2348012345678",
  "email_verified": false,
  "phone_verified": false,
  "date_of_birth": "1995-01-15",
  "image": null,
  "created_at": "2026-12-01T10:00:00.000Z",
  "updated_at": "2026-12-01T10:00:00.000Z",
  "deleted_at": null,
  "banned_at": null,
  "banned_until": null,
  "ban_reason": null
}
```

**Errors** — `400` on validation failure, `409` with `"username already taken"` / `"email already registered"` / `"phone number already registered"`.

#### `POST /api/auth/login`

Rate-limited (`LoginLimit`: 5 per 60 s per IP).

**Request**

```json
{
  "identifier": "zuby012",
  "password": "hunter2hunter2",
  "device_name": "Zuby's Pixel 8",
  "client": "web"
}
```

- `identifier` accepts username, email, **or** phone. Phone format is normalised: `+234 801 234 5678` matches `+2348012345678`.
- `client: "web"` → refresh token in HttpOnly cookie (path `/api`, `SameSite=Strict`, `Secure`, 30 days) and omitted from JSON body.
- `client: anything else` (or omitted) → refresh token returned in JSON body (mobile clients).

**Response `200`**

```json
{
  "user": {
    /* full User */
  },
  "access_token": "eyJhbGciOiJIUzI1NiJ9…",
  "refresh_token": "…64 hex chars…",
  "token_type": "Bearer",
  "expires_in": 900
}
```

`refresh_token` is omitted when `client == "web"`.

**Errors** — `400` on missing fields, `401 "invalid credentials"` (unknown user, wrong password, or dummy-hash comparison — all cases identical), `403 "this account has been suspended"` if the user is banned.

#### `POST /api/auth/refresh`

Rotates the refresh token.

**Request** — the token comes from the `refresh_token` cookie if present, else from JSON body `{ "refresh_token": "…" }`. Response is sent back **the same way** the token arrived.

**Response `200`** — same shape as login:

```json
{
  "user": {
    /* full User */
  },
  "access_token": "…new jwt…",
  "refresh_token": "…new token…",
  "token_type": "Bearer",
  "expires_in": 900
}
```

**Errors** — `401 "invalid refresh token"` (unknown / revoked / expired / reused outside the grace window). On a cookie-path rejection, a `Set-Cookie` header clearing the cookie is added.

**Grace window** — if the old token was rotated by another concurrent request within the last 10 seconds (`ROTATION_GRACE_SECS`), the request is tolerated:

- Web (cookie) path — the winning request already set the new cookie; a fresh access token is issued and no rotation happens.
- Mobile (body) path — `409 "refresh token was just replaced; use the newest one"` — the client should retry with the new token it received from the winning request.

**Replay detection** — if the presented token matches a `previous_token_hash` older than 10 seconds (i.e. replaced a while ago), the session is **revoked** (`revoke_if_reused`), and all subsequent logins on that session fail with `401`.

#### `POST /api/auth/access-token`

Non-rotating. Takes the refresh token (cookie or body) and returns a fresh access token **if the underlying session is still active**. The refresh token itself does not change.

**Request** — `{ "refresh_token": "…" }` in body, or the cookie.

**Response `200`**

```json
{
  "user": {
    /* full User */
  },
  "access_token": "…",
  "token_type": "Bearer",
  "expires_in": 900
}
```

**Errors** — `401 "invalid refresh token"`, `401 "refresh token required"`.

#### `POST /api/auth/logout`

Rate-limited (`LogoutLimit`: 10/min per IP).

**Request** — no body. Cookie `refresh_token` if present, else `{ "refresh_token": "…" }` in body.

**Response `204`** — no body. Session is revoked (`revoke_by_token_hash`); for the cookie path a `Set-Cookie` header clears the cookie.

Idempotent — logging out twice is `204` both times.

#### `PUT /api/auth/password/reset` — **stub**

Route exists, handler returns `200` with an empty body. **Not implemented.**

#### `GET /api/auth/check-username?username=<name>`

Public (not behind `require_auth`).

**Query**

- `username` — the raw username the user typed. Normalised internally with `trim().to_lowercase()`.

**Response `200`**

```json
{ "available": true }
```

`available: false` when the username is taken **or** empty **or** whitespace-only.

**Errors** — none from the handler itself.

### OAuth — `/api/auth/oauth`

Both providers use the standard authorization-code flow with PKCE. `tower-sessions` is used **only** for the handshake state — the resulting app session (JWT + refresh cookie) is identical to the password-login path.

#### `GET /api/auth/oauth/{provider}`

`{provider}` — `google` or `github`.

**Response `302`** — Location is the provider's authorization URL. Sets a `tower-sessions` cookie (`SameSite=Lax`, `Secure` unless `OAUTH_COOKIE_SECURE=false`) containing the CSRF state, PKCE verifier, and provider name.

**Errors** — `400 "unknown OAuth provider: {provider}"` if the provider is not configured (missing env vars).

#### `GET /api/auth/oauth/{provider}/callback`

The provider redirects the browser here.

**Query** — `code`, `state`, optionally `error`.

**Response `302`** — Location is `{FRONTEND_URL}/oauth/callback#access_token=<jwt>&expires_in=900`. Sets the app `refresh_token` cookie (same attributes as password login). The frontend page at `/oauth/callback` reads the access token from the fragment.

**Behaviour**

- Validates `state` against the session, in constant time.
- If the provider returned an `error` query param, returns `400 "oauth provider error: {error}"`.
- Exchanges the code (with the PKCE verifier) using `oauth2` + `oauth2-reqwest`.
- Fetches the provider user:
  - **Google** — `https://openidconnect.googleapis.com/v1/userinfo` (scopes `openid email profile`).
  - **GitHub** — `https://api.github.com/user` (scope `read:user user:email`); if no public email, falls back to `https://api.github.com/user/emails`, picking the primary verified one.
- Resolves the local user:
  1. Existing `accounts` row for `(provider, provider_account_id)` → use that user.
  2. Existing user with the same email → **link** the OAuth account to it.
  3. Neither → create user + OAuth account in one transaction.
- Banned users → `403 "this account has been suspended"`.

**Errors** — `400` for CSRF/state/PKCE failures, `400` when the provider returns no email, `403` for banned accounts.

### OTP — `/api/otp` (protected)

#### `POST /api/otp/request`

Rate-limited (`OtpLimit`: 3 per 10 min per IP).

**Request** — no body. Uses the authenticated user's `email`.

**Response `200`**

```json
{
  "message": "verification code sent",
  "sent_to": "z***@example.com",
  "expires_in": 600,
  "resend_after": 60
}
```

**Behaviour**

- If `email_verified` is already `true` → `409 "email already verified"`.
- If no email on file → `400 "your account has no email address"`.
- Cooldown: `recent_activity` is checked; a request within 60 s returns `429 "please wait {n} seconds before requesting another code"`.
- Hourly cap: 5 codes per hour → `429 "too many codes requested, try again later"`.
- Sends the code via Brevo; a failed send deletes the `verifications` row (cooldown does not punish the user).

#### `POST /api/otp/verify`

**Request**

```json
{ "code": "123456" }
```

**Response `200`** — the updated `User` (with `email_verified: true`).

**Behaviour**

- Validates the code is exactly 6 digits.
- Loads the newest active verification row (`find_active`).
- **Counts the attempt first** (`register_attempt`) — if `attempts >= 5`, returns `429 "too many wrong attempts, please request a new code"`.
- Compares hashes in constant time. Wrong code → `400 "incorrect code"`.
- Marks the code used and `users.email_verified = true` in one transaction (`complete_email_verification`).
- If the transaction returns `false` → `400 "this code can no longer be used, please request a new one"`.

### User — `/api/user` (protected)

#### `GET /api/user/me`

**Response `200`** — full `User` object. The client's own profile endpoint.

#### `PUT /api/user/me/public-key`

**Request**

```json
{
  "public_key": "<base64>",
  "key_type": "x25519"
}
```

`key_type` is optional; default `'x25519'`.

**Response `204`** — no body. Upserts the key; a user can rotate by calling again.

**Errors** — `400 "invalid public key"` (empty or > 4096 bytes).

#### `GET /api/user/{id}/public-key`

**Response `200`**

```json
{
  "user_id": "…uuid…",
  "public_key": "<base64>",
  "key_type": "x25519",
  "updated_at": "2026-12-17T…Z"
}
```

**Errors** — `404 "not found"` if the user has not uploaded a key (or does not exist / is banned).

#### `GET /api/user/{id}`

**Response `200`** — public profile with follow stats:

```json
{
  "id": "…uuid…",
  "username": "zuby012",
  "nickname": "Zuby",
  "first_name": "Zuby",
  "last_name": "Z",
  "image": "https://…",
  "bio": "Building Kivo",
  "about": "Some longer text",
  "created_at": "2026-01-15T10:00:00.000Z",
  "followers_count": 42,
  "following_count": 17,
  "is_following": false,
  "is_self": false
}
```

- `is_following` is **per-caller** — always `false` when viewing your own profile.
- `is_self` is `true` when the caller is the profile being viewed.
- `posts_count` is **omitted** when there is no posts system (currently always omitted).
- **`email_verified` and `phone_verified` are NOT included** — those are only in `/api/user/me`.

**Errors** — `404 "not found"` for missing, soft-deleted, or banned users. `400` for a malformed UUID.

#### `GET /api/user/search/users?q=<term>&limit=<n>`

Rate-limited (`SearchLimit` — 60/min per IP).

**Query**

- `q` — required. `q.len() < 3` returns an empty array.
- `limit` — optional; clamped to `1..=100`, default 20.

**Behaviour** — partial, case-insensitive **username** match (`ILIKE '%term%'` with `%`/`_` escaped) **OR** exact **phone** match after E.164 normalisation.

**Response `200`**

```json
{
  "results": [
    {
      "id": "…uuid…",
      "username": "zuby012",
      "nickname": "Zuby",
      "first_name": "Zuby",
      "last_name": "Z",
      "image": "https://…"
    }
  ]
}
```

Banned / soft-deleted users are excluded. Email, phone, DOB, ban state are never returned.

#### `GET /api/user/{id}/followers?cursor=<opaque>&limit=<n>`

**Response `200`**

```json
{
  "followers": [
    {
      "id": "…uuid…",
      "username": "zuby012",
      "nickname": "Zuby",
      "first_name": "Zuby",
      "last_name": "Z",
      "image": "https://…",
      "is_following": true
    }
  ],
  "next_cursor": "1734523200000000|0796fe20-ce74-46a8-9257-52726e155e2d"
}
```

`next_cursor` is **omitted** on the last page. Ordering: newest follow first. `is_following` per item = "does the **caller** follow this listed user". A follower who has since been soft-deleted is filtered out of the list (counts on the profile may be 1 higher in that case).

#### `GET /api/user/{id}/following?cursor=<opaque>&limit=<n>`

Same shape, keyed `following` instead of `followers`.

### Follow — `/api/follow` (protected)

#### `POST /api/follow/{user_id}`

**Request** — no body.

**Response `200`**

```json
{ "is_following": true, "followers_count": 43 }
```

Both fields reflect the **post-action** state — `followers_count` is the target's count after the follow.

**Behaviour** — **idempotent**. Following an already-followed user returns the same `200` body.

**Errors**

- `400 "cannot follow yourself"` when `user_id == auth.user_id`.
- `404 "not found"` when the target does not exist / soft-deleted / banned.
- `400` for a malformed UUID.

**No socket event** — follow notifications were removed.

#### `DELETE /api/follow/{user_id}`

**Response `200`**

```json
{ "is_following": false, "followers_count": 42 }
```

**Behaviour** — **idempotent**. Unfollowing someone you did not follow still returns `200` with the current count.

**Errors** — same as `POST`.

### Messages — `/api/messages` (protected)

#### `GET /api/messages?since=<iso8601>`

Syncs offline messages and outgoing status updates since `since`. **After returning, both message bodies and terminal statuses are deleted from the database.**

**Query**

- `since` — ISO 8601 timestamp. Defaults to **30 days ago** when omitted.

**Response `200`**

```json
{
  "messages": [
    {
      "id": "…uuid-as-string…",
      "kind": "direct",
      "chat": "sender_uuid",
      "chat_name": "Zuby",
      "chat_image": "https://…",
      "sender_id": "sender_uuid",
      "sender_name": "Zuby",
      "sender_image": "https://…",
      "body": "hello",
      "image_url": null,
      "created_at": "2026-12-20T14:30:00.000Z"
    }
  ],
  "status_updates": [
    { "id": "…message-id…", "status": "delivered" },
    { "id": "…message-id…", "status": "viewed" }
  ]
}
```

- `messages` — direct messages where the caller is the **recipient**, created after `since`. Group messages where the caller is a member (joined before the message) also appear (group feature disabled currently, so always empty).
- `status_updates` — direct messages the caller **sent** whose status changed since `since`. Includes `sent`/`delivered`/`viewed`. Terminal `viewed` statuses are removed from the DB after this response.

**Deletion behaviour** (this endpoint has side effects — that is the point):

- All `messages` rows just returned are deleted (`DELETE … WHERE id = ANY($ids) AND recipient_id = $me AND kind = 'direct'`).
- All `message_status` rows with `status = 'viewed'` from `status_updates` are deleted (`DELETE … WHERE id = ANY($ids) AND sender_id = $me AND status = 'viewed'`).
- `sent` / `delivered` status rows are **kept** — later acks need them.

**If the network drops after the delete**, the messages are lost. The client can safely retry (empty response) but the data is gone — this is the accepted cost of "delete on sync" without an explicit ack protocol.

**Errors** — `400 "invalid 'since' timestamp"` on parse failure.

### TURN — `/api/turn-credentials` (protected)

#### `GET /api/turn-credentials`

**Response `200`** — Cloudflare's TURN credentials JSON, passed through verbatim:

```json
{
  "iceServers": [
    {
      "urls": ["stun:stun.cloudflare.com:3478", "stun:stun.cloudflare.com:443"]
    },
    {
      "urls": [
        "turn:turn.cloudflare.com:3478?transport=udp",
        "turn:turn.cloudflare.com:443?transport=udp",
        "turn:turn.cloudflare.com:3478?transport=tcp",
        "turn:turn.cloudflare.com:80?transport=tcp",
        "turns:turn.cloudflare.com:5349?transport=tcp",
        "turns:turn.cloudflare.com:443?transport=tcp"
      ],
      "username": "…opaque…",
      "credential": "…opaque…"
    }
  ]
}
```

Credentials have a **24-hour TTL** (`ttl: 86400` sent to Cloudflare). The browser passes `iceServers` directly into `new Peer(id, { config: { iceServers } })`.

**Errors** — `500` if `TURN_KEY_ID` / `TURN_KEY_API_TOKEN` are missing or Cloudflare rejects the request.

**Frontend hint**: Cloudflare's response can include a `turn:turn.cloudflare.com:53` URL — browsers block port 53, so filter it out client-side if ICE gathering stalls.

---

## Socket.IO reference

Server: `socketioxide` 0.18. Path: `/socket.io/`.

### Connection handshake

```
socket.io CONNECT:  auth = { token: <JWT access token> }
```

Server behavior in `on_connect`:

1. **Origin check** — compares the `Origin` header against `SOCKET_ALLOWED_ORIGINS`. Rejects with `socket.disconnect()` if not allowed.
2. **JWT verification** — `tokens::decode_access_token(&state.jwt_secret, &auth.token)`. Rejects on invalid signature or expired `exp`.
3. **`SocketUser` extension** — stores `{ user_id, session_id }` in `socket.extensions`. Handlers read identity from here, **never** from client payloads.
4. **`socket.join(user_id.to_string())`** — every socket joins its own user room. This is how `socket.to(recipient).emit(...)` reaches all of that user's devices.
5. **Presence** — `state.user_connected(user_id)`; if this is the user's first socket and they are not in a grace period, broadcasts `presence:update { user_id, online: true }` to `watch:<user_id>`.
6. **Pending voice notes flush** — any `voice:new` queued while the user was offline is emitted now, one per note.
7. Registers all event handlers (below).

### Events — client → server

#### `message:send`

**Payload**

```json
{
  "id": "<client-generated uuid-as-string>",
  "kind": "direct",
  "to": "<recipient user id uuid>",
  "body": "hello"
}
```

`kind: "group"` is **rejected** with `{ ok: false, error: "group messaging is not yet available" }`.

**Ack** — provided by the client's emit callback:

```json
{ "ok": true, "created_at": "2026-12-20T14:30:00.123Z" }
```

or

```json
{ "ok": false, "error": "invalid recipient" }
```

**Server behavior** (direct only):

1. Sender id from `socket.extensions`. Empty `id` or `body` → `{ ok: false, error: "id and body are required" }`.
2. Loads the sender profile (`db::users::find_by_id`).
3. Builds `IncomingMessage` with `chat = sender_id`, `chat_name = sender.nickname || sender.username`, `chat_image = sender.image`, `sender_name`, `sender_image`.
4. **`message_status::insert_sent`** — always writes `(id, sender, recipient, created_at, status='sent')`. If this fails, ack is `{ ok: false, error: "could not record status" }` and no further steps run.
5. **Conditional body storage** — `should_store = !state.is_user_online(recipient)`. If the recipient has no open socket, `messages::insert` (body storage). If they are online, no body row.
6. `socket.to(recipient).emit("message:new", &incoming)` — delivers to all of the recipient's sockets.
7. Ack `{ ok: true, created_at }`.

**Sender's own devices do NOT receive `message:new`** — they already have the message locally in SQLocal.

#### `message:delivered`

**Payload**

```json
{ "ids": ["msg-id-1", "msg-id-2"] }
```

**No ack.**

**Server behavior**:

1. Sender id from socket extension.
2. `message_status::mark_delivered(&ids, recipient_id)` — updates rows where `recipient_id = $me` AND `status = 'sent'`. `RETURNING id, sender_id` — only rows that **actually transitioned** are emitted.
3. For each transitioned row: `socket.to(sender_id).emit("message:status", { id, status: "delivered" })` — reaches the sender's user room.
4. Voice-note ids: also reads `voice_note_senders` map to find the sender id (voice notes have no DB row). Emits `message:status { id, status: "delivered" }` for those **without removing** the map entry (viewed may follow).

#### `message:viewed`

**Payload** — same shape as `message:delivered`:

```json
{ "ids": ["msg-id-1"] }
```

**No ack.**

**Server behavior**:

1. `message_status::mark_viewed(&ids, recipient_id)` — updates rows where `status IN ('sent', 'delivered')`. Returns transitioned rows.
2. Emits `message:status { id, status: "viewed" }` to the sender's room.
3. Voice notes: looks up `voice_note_senders`, emits `message:status { id, status: "viewed" }`, and **removes** the map entry (viewed is terminal).

#### `typing`

**Payload**

```json
{
  "kind": "direct",
  "to": "<recipient user id uuid>",
  "state": "start"
}
```

`state` — `"start"` or `"stop"`. `kind` must be `"direct"`.

**No ack.**

**Server behavior**:

- Validates `state ∈ {start, stop}`, `kind == "direct"`, `to` is a UUID and not the caller.
- `socket.to(recipient).emit("typing", { kind: "direct", chat: sender_id, from: sender_id, state })` — recipient's devices get it, sender's own devices do not.
- **No server-side rate limit** (deferred).

#### `presence:subscribe`

**Payload**

```json
{ "user_ids": ["uuid1", "uuid2"] }
```

**No ack.**

**Server behavior**:

- Filters to valid UUIDs, dedupes, truncates to 200 ids.
- Joins `watch:<user_id>` room for each.
- **Snapshot**: emits one `presence:update { user_id, online }` **per requested user** to this socket. `online` is `is_visible_online(user_id)` — true if the user has an open socket **or** is in the 3-minute grace period.

#### `presence:unsubscribe`

Same shape as `presence:subscribe`. Removes the socket from each `watch:<user_id>` room.

#### `presence:offline`

**Payload** — `{}` (empty). Sent by the client **only on explicit logout**.

**No ack.**

**Server behavior**:

- Removes any pending grace timer for the user.
- If the user was online or in grace → broadcasts `presence:update { user_id, online: false }` to `watch:<user_id>` immediately.

#### `call:signal`

**Payload**

```json
{
  "to": "<peer user id uuid>",
  "type": "cancel"
}
```

`type` ∈ `"cancel"`, `"reject"`, `"end"`, `"switch-video"`, `"switch-audio"`. Any other value is dropped silently.

**No ack.**

**Server behavior**:

- Sender id from socket extension.
- `socket.to(recipient).emit("call:signal", { from: sender_id, type })` — recipient's devices receive it; **`from` is server-filled**.

#### `voice:send`

**Payload** — socket.io binary attachment:

```json
{
  "id": "<client-generated uuid>",
  "kind": "direct",
  "to": "<recipient user id uuid>",
  "mime": "audio/webm;codecs=opus",
  "duration_ms": 25000,
  "data": <ArrayBuffer>
}
```

**Ack** — provided by the client's emit callback:

```json
{ "ok": true, "delivered": true }
```

or

```json
{ "ok": true, "delivered": false }
```

or

```json
{ "ok": false, "error": "voice note too large" }
```

**Validation**:

- `id` non-empty, `mime` non-empty, `data` non-empty.
- `duration_ms`: `1..=360_000` (max 6 minutes).
- `data.len() <= 2_000_000` (~2 MB — cap slightly below `max_payload`).
- `kind == "direct"` — group voice notes return `"group voice notes are not yet available"`.
- `to` valid UUID ≠ caller.
- **max_payload** on the socket builder must be ≥ 4 MB for a 6-minute note to fit.

**Server behavior**:

1. Load sender profile.
2. `voice_note_senders.insert(id, (sender_id, Instant::now()))` — the routing map for later `message:delivered`/`viewed`.
3. If `is_user_online(recipient)` — emit `voice:new` to `recipient`'s room, ack `{ ok: true, delivered: true }`.
4. If offline — push a `PendingVoiceNote` into `pending_voice_notes[recipient]`, ack `{ ok: true, delivered: false }`.
5. **No DB write.** Voice notes are ephemeral.
6. Queue cap (add if not applied): reject with `{ ok: false, error: "recipient has too many pending voice notes" }` if the queue exceeds 20 notes.

**Offline queue is in-memory** — a server restart while notes are queued loses them. The routing map entry expires after 24h via the purge job.

### Events — server → client

#### `message:new`

Payload is `IncomingMessage`:

```json
{
  "id": "…",
  "kind": "direct",
  "chat": "<sender user id, or group id>",
  "chat_name": "<sender display name or group name>",
  "chat_image": "url | null",
  "sender_id": "sender uuid",
  "sender_name": "sender display name",
  "sender_image": "url | null",
  "body": "text",
  "image_url": "url | null",
  "created_at": "ISO 8601 UTC"
}
```

Emitted on `message:send`. **Not** emitted to the sender's own socket. Group messages (when enabled) go per-member to each member's user room.

#### `message:status`

```json
{ "id": "msg-id", "status": "delivered" }
```

`status` ∈ `"delivered"` | `"viewed"`. Emitted to the **sender's** user room after the recipient acks.

#### `typing`

```json
{
  "kind": "direct",
  "chat": "<sender user id>",
  "from": "<sender user id>",
  "state": "start"
}
```

#### `presence:update`

```json
{ "user_id": "…uuid…", "online": true }
```

Emitted:

- As a snapshot: one per user after `presence:subscribe`.
- On a user's first socket connect when they were **not** already online or in grace.
- When a user's last socket disconnects and the **3-minute grace timer fires** without reconnection.
- Immediately when a user emits `presence:offline` (explicit logout).

#### `call:signal`

```json
{ "from": "<sender user id>", "type": "reject" }
```

`type` ∈ `cancel | reject | end | switch-video | switch-audio`. Server always fills `from`.

#### `voice:new`

```json
{
  "id": "…",
  "kind": "direct",
  "chat": "<sender uuid>",
  "chat_name": "Zuby",
  "chat_image": "url | null",
  "sender_id": "…",
  "mime": "audio/webm;codecs=opus",
  "duration_ms": 25000,
  "data": <ArrayBuffer>,
  "created_at": "ISO 8601 UTC"
}
```

`data` is a binary attachment — the frontend reads it as an `ArrayBuffer`.

### Presence grace period

- Disconnect of the **last** socket starts a **180-second** timer.
- Reconnect within the timer cancels the offline broadcast — no flicker.
- Timer fires with the user still disconnected → `presence:update { online: false }`.
- Explicit `presence:offline` skips the timer.
- The timer is `tokio::spawn` + `sleep(180s)` + a generation check (`complete_grace`) to handle reconnects.
- On server restart: all timers, `online_users`, and pending voice notes are lost. Presence resets to "everyone offline" — subscribers re-subscribe on reconnect and get fresh snapshots.

### Disconnection

On `socket.on_disconnect`:

- The user count in `online_users` is decremented.
- If it reaches 0, a grace timer is scheduled (presence).
- The socket leaves all rooms automatically (including `watch:*` and personal rooms).

---

## Background jobs

Spawned at startup in `main.rs`:

```rust
tokio::spawn(purge::run(state.clone()));
```

Runs **once at startup** and then **once per hour**, logging only if it deleted something.

| What                             | Delete condition                                                                                 |
| -------------------------------- | ------------------------------------------------------------------------------------------------ |
| `sessions`                       | `expires_at < now() - 7 days` **or** `revoked_at < now() - 7 days`                               |
| `verifications`                  | `expires_at < now() - 24 hours`                                                                  |
| `users`                          | `deleted_at < now() - 30 days` (hard-deletes; cascades to accounts, sessions, follows, messages) |
| `messages`                       | `expires_at < now()` (30 days after `created_at`)                                                |
| `message_status`                 | `expires_at < now()` (30 days)                                                                   |
| `voice_note_senders` (in-memory) | entries older than `24h` (by `Instant`)                                                          |

The voice-note routing map TTL bounds the "sender id we know nothing else about" state — a note that is never delivered or viewed is dropped from the map after 24h so the sender's dot does not stay at `delivered` forever.

---

## Error format

Every error response is:

```json
{ "error": "<human-readable message>" }
```

| Code                        | Meaning                                                                                        |
| --------------------------- | ---------------------------------------------------------------------------------------------- |
| `400 Bad Request`           | Validation failure, malformed UUID, invalid JSON body, invalid cursor                          |
| `401 Unauthorized`          | Missing/invalid/expired access token, invalid refresh token, `session is no longer active`     |
| `403 Forbidden`             | Banned account                                                                                 |
| `404 Not Found`             | User, key, message not found                                                                   |
| `409 Conflict`              | Username/email/phone already taken, race-condition refresh (`refresh token was just replaced`) |
| `429 Too Many Requests`     | Rate limits, OTP cooldown, OTP hourly cap, OTP attempt cap                                     |
| `500 Internal Server Error` | DB failure, email send failure, Cloudflare TURN failure                                        |

Rate-limited responses also carry `Retry-After` (seconds) when the limiter provided one.

`500` bodies are always `{"error": "Internal Server Error"}` — the real error is in the server log, never returned to the client.

---

## Known limitations & deferred features

- **Group messaging** — code removed; tables exist. `message:send` with `kind: "group"` returns an error. `messages::fetch_since` and the `group_members` join stay in place so the group feature can be revived without a new migration.
- **Follow notifications** — the `follow:new` socket event was removed. The frontend has no listener for it.
- **Typing rate limit** — server does not throttle `typing` start events. A misbehaving client can spam; the frontend promises one start per 2.5s per chat.
- **Message encryption** — not implemented. `body` is plaintext. `user_public_keys` is in place for a future E2E design, but no endpoint encrypts or decrypts anything.
- **Password reset** — the route `/api/auth/password/reset` exists but its handler is a no-op returning `200`. The reset flow (email OTP + new password) is not implemented.
- **Phone OTP verification** — `phone_verified` exists on `users`, `verify_phone` is a valid `purpose` string, but no handler exists to send or verify phone codes.
- **User profile editing** — no endpoint to update `nickname`, `first_name`, `last_name`, `image`, `bio`, `about`, `email`, or `phone` after registration.
- **Account deletion** — no endpoint to soft-delete a user. The purge job handles users once they are marked deleted, but nothing marks them.
- **Session management UI** — no endpoint to list sessions or revoke a specific session. `POST /api/auth/logout` revokes the session of the refresh token presented to it.
- **Admin endpoints** — no way to set `banned_at` / `banned_until` / `ban_reason`. Bans must be applied via SQL.
- **Multi-device E2E** — deferred along with encryption.
- **Voice note durability** — the offline queue and the sender-routing map are in-memory. A server restart loses queued notes and any unacked status transitions for voice notes.
- **Delete-on-sync data loss** — if the network drops between "sync response built" and "client received it", those messages are gone. A proper ack protocol would require a new endpoint.
- **Apple OAuth** — not implemented (requires paid Apple Developer Program membership and HTTPS-only redirect URLs).
- **TURN credential caching** — every `/api/turn-credentials` call hits Cloudflare. No cache. Fine at small scale; add a per-user 5-minute cache if it becomes a cost or latency problem.

---

## Summary

Kivo Server is an **auth-first messaging backend** with a clean separation:

- **HTTP** for all account operations, profiles, follow graph, and sync.
- **Socket.IO** for real-time delivery, presence, typing, call signaling, and ephemeral voice notes.
- **PostgreSQL** as the source of truth for accounts, follows, and message status. **SQLocal on the client** is the source of truth for message bodies; the server stores only what has to be stored (offline bodies, status transitions, and pending voice-note routing).
- **Migrations and `.sqlx/` cache** are first-class — the build depends on them being in sync. `SQLX_OFFLINE=true cargo check` before every push is the guardrail.

If you get lost, the file next to whatever you're changing is the answer:

- `src/state.rs` — what the app has access to
- `src/db/*.rs` — what touches the database
- `src/socket.rs` — what happens over the wire
- `src/apis/*/handlers.rs` — what each HTTP endpoint does
- `src/apis.rs` — how the routes are wired
