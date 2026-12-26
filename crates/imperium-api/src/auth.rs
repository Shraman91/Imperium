//! Authentication (Local Guest Mode & optional Firebase RS256 JWKS) and single-use WS tickets.
//!
//! Security invariants:
//! - Never accepts spoofable `Authorization: Bearer dev:<uid>` headers or `?devUser=` query params.
//! - Stores only SHA-256 hashes of opaque guest session cookies and WS tickets.
//! - Rejects WS tokens/tickets placed in URL query strings; tickets travel in the first WS frame.

use crate::config::{ApiConfig, AuthMode};
use crate::error::ApiError;
use crate::storage::LocalProjectStore;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::{HeaderMap, Uri};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use uuid::Uuid;

/// Name of the `HttpOnly` cookie holding the opaque Local Guest token.
pub const GUEST_COOKIE_NAME: &str = "imperium_guest_session";

/// Authenticated caller identity resolved exclusively on the backend.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Principal {
    /// Stable owner ID (`guest_<uuid>` in Local Guest mode, Firebase `sub` in Cloud mode).
    pub id: String,
    /// True if authenticated as an ephemeral/local guest.
    pub is_guest: bool,
}

/// Ticket record stored behind its SHA-256 digest.
#[derive(Debug, Clone)]
struct TicketRecord {
    principal: Principal,
    session_id: String,
    expires_at: Instant,
}

/// Bounded store for single-use, short-lived opaque WebSocket tickets.
#[derive(Clone)]
pub struct WsTicketStore {
    inner: Arc<RwLock<BTreeMap<String, TicketRecord>>>,
    ttl: Duration,
    max_tickets: usize,
}

impl WsTicketStore {
    /// Create a bounded ticket store.
    pub fn new(ttl: Duration, max_tickets: usize) -> Self {
        Self {
            inner: Arc::new(RwLock::new(BTreeMap::new())),
            ttl,
            max_tickets,
        }
    }

    /// Mint a 256-bit opaque single-use ticket bound to `(principal, session_id)`.
    pub async fn mint(&self, principal: Principal, session_id: String) -> Result<String, ApiError> {
        let raw_ticket = mint_opaque_hex_token()?;
        let hash = sha256_hex(&raw_ticket);
        let now = Instant::now();
        let mut map = self.inner.write().await;
        map.retain(|_, rec| rec.expires_at > now);
        if map.len() >= self.max_tickets {
            return Err(ApiError::TooManyRequests(
                "WebSocket ticket store capacity reached".to_string(),
            ));
        }
        map.insert(
            hash,
            TicketRecord {
                principal,
                session_id,
                expires_at: now + self.ttl,
            },
        );
        Ok(raw_ticket)
    }

    /// Atomically consume a ticket; fails if missing, expired, or already redeemed.
    pub async fn redeem(&self, raw_ticket: &str) -> Result<(Principal, String), ApiError> {
        if raw_ticket.len() != 64 || !raw_ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ApiError::Unauthorized(
                "invalid WebSocket ticket".to_string(),
            ));
        }
        let hash = sha256_hex(raw_ticket);
        let now = Instant::now();
        let mut map = self.inner.write().await;
        let Some(rec) = map.remove(&hash) else {
            return Err(ApiError::Unauthorized(
                "WebSocket ticket invalid or already used".to_string(),
            ));
        };
        if rec.expires_at <= now {
            return Err(ApiError::Unauthorized(
                "WebSocket ticket expired".to_string(),
            ));
        }
        Ok((rec.principal, rec.session_id))
    }
}

/// Manages hashed opaque guest cookies backed atomically by [`LocalProjectStore`].
#[derive(Clone)]
pub struct GuestStore {
    inner: Arc<RwLock<BTreeMap<String, String>>>,
    storage: LocalProjectStore,
    max_guests: usize,
}

impl GuestStore {
    /// Load any existing hashed guest records from local storage.
    pub async fn load(config: &ApiConfig, storage: LocalProjectStore) -> Result<Self, ApiError> {
        let hashes = storage.load_guest_hashes().await?;
        Ok(Self {
            inner: Arc::new(RwLock::new(hashes)),
            storage,
            max_guests: config.max_guests,
        })
    }

    /// Resolve a raw cookie token if valid.
    pub async fn resolve(&self, raw_token: &str) -> Option<Principal> {
        if raw_token.len() != 64 || !raw_token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let hash = sha256_hex(raw_token);
        let map = self.inner.read().await;
        map.get(&hash).map(|id| Principal {
            id: id.clone(),
            is_guest: true,
        })
    }

    /// Mint a brand-new opaque 256-bit guest token and persist its SHA-256 hash atomically.
    pub async fn mint(&self) -> Result<(String, Principal), ApiError> {
        let raw_token = mint_opaque_hex_token()?;
        let hash = sha256_hex(&raw_token);
        let principal_id = format!("guest_{}", Uuid::new_v4().simple());
        let snapshot = {
            let mut map = self.inner.write().await;
            if map.len() >= self.max_guests {
                return Err(ApiError::TooManyRequests(
                    "guest session capacity reached".to_string(),
                ));
            }
            map.insert(hash, principal_id.clone());
            map.clone()
        };
        self.storage.save_guest_hashes(&snapshot).await?;
        Ok((
            raw_token,
            Principal {
                id: principal_id,
                is_guest: true,
            },
        ))
    }
}

/// Optional Firebase RS256 JWKS verifier (enabled via `--features firebase`).
#[cfg(feature = "firebase")]
pub struct FirebaseJwtVerifier {
    project_id: String,
    http: reqwest::Client,
    cache: RwLock<JwksCache>,
}

#[cfg(feature = "firebase")]
struct JwksCache {
    jwks: Option<jsonwebtoken::jwk::JwkSet>,
    fetched_at: Option<Instant>,
}

#[cfg(feature = "firebase")]
impl FirebaseJwtVerifier {
    const JWKS_URL: &'static str =
        "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";
    const CACHE_TTL: Duration = Duration::from_secs(3600);
    const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

    /// Construct a Firebase ID token verifier for `project_id`.
    pub fn new(project_id: String) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| ApiError::Internal(format!("reqwest init failed: {e}")))?;
        Ok(Self {
            project_id,
            http,
            cache: RwLock::new(JwksCache {
                jwks: None,
                fetched_at: None,
            }),
        })
    }

    /// Verify a Firebase RS256 ID token and return its owning [`Principal`].
    pub async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};

        let header = decode_header(token)
            .map_err(|_| ApiError::Unauthorized("invalid JWT header".to_string()))?;
        if header.alg != Algorithm::RS256 {
            return Err(ApiError::Unauthorized(
                "JWT must use RS256 algorithm".to_string(),
            ));
        }
        let kid = header
            .kid
            .ok_or_else(|| ApiError::Unauthorized("JWT missing key id".to_string()))?;

        let jwk = self.find_jwk(&kid).await?;
        let decoding_key = DecodingKey::from_jwk(&jwk)
            .map_err(|_| ApiError::Unauthorized("invalid Firebase JWK".to_string()))?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[self.project_id.as_str()]);
        let issuer = format!("https://securetoken.google.com/{}", self.project_id);
        validation.set_issuer(&[issuer.as_str()]);
        validation.validate_exp = true;

        #[derive(serde::Deserialize)]
        struct Claims {
            sub: String,
        }

        let data = decode::<Claims>(token, &decoding_key, &validation)
            .map_err(|_| ApiError::Unauthorized("invalid or expired Firebase token".to_string()))?;
        if data.claims.sub.trim().is_empty() {
            return Err(ApiError::Unauthorized("JWT missing subject".to_string()));
        }
        Ok(Principal {
            id: data.claims.sub,
            is_guest: false,
        })
    }

    async fn find_jwk(&self, kid: &str) -> Result<jsonwebtoken::jwk::Jwk, ApiError> {
        let now = Instant::now();
        {
            let guard = self.cache.read().await;
            let fresh = guard
                .fetched_at
                .is_some_and(|t| now.duration_since(t) < Self::CACHE_TTL);
            if fresh
                && let Some(ref set) = guard.jwks
                && let Some(jwk) = set.find(kid)
            {
                return Ok(jwk.clone());
            }
        }

        let mut guard = self.cache.write().await;
        let can_refresh = guard
            .fetched_at
            .is_none_or(|t| now.duration_since(t) >= Self::MIN_REFRESH_INTERVAL);
        if can_refresh {
            let resp = self
                .http
                .get(Self::JWKS_URL)
                .send()
                .await
                .map_err(|e| ApiError::Internal(format!("JWKS fetch failed: {e}")))?;
            if !resp.status().is_success() {
                return Err(ApiError::Internal(format!(
                    "JWKS fetch returned {}",
                    resp.status()
                )));
            }
            let set: jsonwebtoken::jwk::JwkSet = resp
                .json()
                .await
                .map_err(|e| ApiError::Internal(format!("JWKS parse failed: {e}")))?;
            guard.jwks = Some(set);
            guard.fetched_at = Some(now);
        }

        guard
            .jwks
            .as_ref()
            .and_then(|set| set.find(kid))
            .cloned()
            .ok_or_else(|| ApiError::Unauthorized("unknown Firebase signing key".to_string()))
    }
}

/// Combined authenticator enforcing zero spoofable dev bypasses.
#[derive(Clone)]
pub struct Authenticator {
    mode: AuthMode,
    guests: GuestStore,
    #[cfg(feature = "firebase")]
    firebase: Option<Arc<FirebaseJwtVerifier>>,
}

impl Authenticator {
    /// Construct an authenticator for the configured [`AuthMode`].
    pub fn new(mode: AuthMode, guests: GuestStore) -> Result<Self, ApiError> {
        #[cfg(feature = "firebase")]
        let firebase = match &mode {
            AuthMode::LocalGuest => None,
            AuthMode::Firebase { project_id } => {
                Some(Arc::new(FirebaseJwtVerifier::new(project_id.clone())?))
            }
        };
        #[cfg(not(feature = "firebase"))]
        if matches!(mode, AuthMode::Firebase { .. }) {
            return Err(ApiError::Forbidden(
                "firebase feature not compiled into imperium-api".to_string(),
            ));
        }
        Ok(Self {
            mode,
            guests,
            #[cfg(feature = "firebase")]
            firebase,
        })
    }

    /// Active auth mode label for `/api/v1/auth/me`.
    pub fn mode_label(&self) -> &'static str {
        match self.mode {
            AuthMode::LocalGuest => "local_guest",
            AuthMode::Firebase { .. } => "firebase",
        }
    }

    /// Borrow guest store.
    pub const fn guests(&self) -> &GuestStore {
        &self.guests
    }

    /// Explicitly reject spoofable dev headers and query bypasses on every request.
    pub fn reject_spoofed_dev_bypass(headers: &HeaderMap, uri: &Uri) -> Result<(), ApiError> {
        if let Some(auth_val) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            let trimmed = auth_val.trim();
            if let Some(token) = trimmed
                .strip_prefix("Bearer ")
                .or_else(|| trimmed.strip_prefix("bearer "))
                && token.trim_start().to_ascii_lowercase().starts_with("dev:")
            {
                return Err(ApiError::Unauthorized(
                    "spoofable `Bearer dev:` tokens are forbidden".to_string(),
                ));
            }
        }
        if let Some(query) = uri.query() {
            for pair in query.split('&') {
                let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
                if key == "devuser" || key == "dev_user" {
                    return Err(ApiError::Unauthorized(
                        "spoofable `devUser` query parameters are forbidden".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Reject any token or ticket placed inside a WebSocket URL query string.
    pub fn reject_ws_query_credentials(uri: &Uri) -> Result<(), ApiError> {
        if let Some(query) = uri.query() {
            for pair in query.split('&') {
                let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
                if matches!(
                    key.as_str(),
                    "token" | "ticket" | "auth" | "access_token" | "jwt" | "devuser" | "dev_user"
                ) {
                    return Err(ApiError::BadRequest(
                        "credentials must not be sent in WebSocket URL query strings".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Authenticate an HTTP request according to the configured [`AuthMode`].
    pub async fn authenticate(
        &self,
        headers: &HeaderMap,
        uri: &Uri,
    ) -> Result<Principal, ApiError> {
        Self::reject_spoofed_dev_bypass(headers, uri)?;
        match &self.mode {
            AuthMode::LocalGuest => {
                let raw_cookie = extract_cookie(headers, GUEST_COOKIE_NAME).ok_or_else(|| {
                    ApiError::Unauthorized(
                        "missing guest session cookie; call POST /api/v1/auth/guest first"
                            .to_string(),
                    )
                })?;
                self.guests.resolve(raw_cookie).await.ok_or_else(|| {
                    ApiError::Unauthorized("invalid or expired guest session cookie".to_string())
                })
            }
            AuthMode::Firebase { .. } => {
                #[cfg(feature = "firebase")]
                {
                    let raw = headers
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| {
                            s.strip_prefix("Bearer ")
                                .or_else(|| s.strip_prefix("bearer "))
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            ApiError::Unauthorized("missing Firebase Bearer token".to_string())
                        })?;
                    let verifier = self.firebase.as_ref().ok_or_else(|| {
                        ApiError::Internal("missing firebase verifier".to_string())
                    })?;
                    verifier.verify(raw).await
                }
                #[cfg(not(feature = "firebase"))]
                {
                    Err(ApiError::Forbidden(
                        "firebase feature not compiled".to_string(),
                    ))
                }
            }
        }
    }
}

/// Generate a 256-bit CSPRNG token encoded as 64 lowercase hex chars.
pub fn mint_opaque_hex_token() -> Result<String, ApiError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| ApiError::Internal(format!("CSPRNG unavailable: {e}")))?;
    Ok(hex_encode(&bytes))
}

/// Compute lowercase SHA-256 hex digest of `input`.
pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex_encode(&digest)
}

/// Extract a named cookie value from HTTP `Cookie` headers.
pub fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for val in headers.get_all(COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == name
                && !v.trim().is_empty()
            {
                return Some(v.trim());
            }
        }
    }
    None
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
