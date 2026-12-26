//! API server configuration, auth mode selection, limits, and fail-closed production guards.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;

/// Runtime environment mode controlling fail-closed authentication checks.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Environment {
    /// Local development (defaults to `LocalGuest` when Firebase is unconfigured).
    Development,
    /// Production/release (fails closed unless Firebase or explicit `local_guest` is configured).
    Production,
}

/// Authentication mode for REST and WebSocket endpoints.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AuthMode {
    /// Explicit local/self-hosted guest mode using opaque `HttpOnly` CSPRNG cookies.
    LocalGuest,
    /// Firebase RS256 ID token verification via cached Google public JWKS.
    Firebase {
        /// Firebase project ID expected in JWT `aud` and `iss`.
        project_id: String,
    },
}

/// Configuration validation errors raised at server startup.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Invalid environment variable value.
    #[error("invalid configuration for `{key}`: {reason}")]
    Invalid {
        /// Configuration key name.
        key: &'static str,
        /// Explanation.
        reason: String,
    },
    /// Production boot attempted without valid authentication configuration.
    #[error(
        "production mode requires FIREBASE_PROJECT_ID (with `firebase` feature) or explicit IMPERIUM_AUTH_MODE=local_guest"
    )]
    FailClosedAuthRequired,
    /// Firebase mode requested without compiling the `firebase` Cargo feature.
    #[error(
        "IMPERIUM_AUTH_MODE=firebase requires compiling imperium-api with `--features firebase`"
    )]
    FirebaseFeatureDisabled,
}

/// Operational and resource limits enforced by `imperium-api`.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// Environment mode.
    pub env: Environment,
    /// Selected authentication mode.
    pub auth_mode: AuthMode,
    /// Public API / WebSocket bind address.
    pub bind_addr: SocketAddr,
    /// Dedicated internal Prometheus `/metrics` listener address.
    pub metrics_bind_addr: SocketAddr,
    /// Explicit CORS allowed origins (never `*` with credentials).
    pub allowed_origins: Vec<String>,
    /// Set `Secure` attribute on guest session cookies (enable behind HTTPS).
    pub cookie_secure: bool,
    /// Directory for atomic local JSON guest/project persistence.
    pub data_dir: PathBuf,
    /// Maximum concurrent active simulation sessions across the process.
    pub max_sessions: usize,
    /// Maximum active sessions owned by a single principal.
    pub max_sessions_per_owner: usize,
    /// Maximum concurrent active guest sessions stored on disk.
    pub max_guests: usize,
    /// Maximum saved topology JSON projects per owner.
    pub max_saved_projects_per_owner: usize,
    /// Maximum HTTP JSON request body and saved project size in bytes.
    pub max_body_bytes: usize,
    /// Bounded command inbox capacity per session actor.
    pub session_inbox_capacity: usize,
    /// Bounded control-lane broadcast channel capacity per session before closing slow WS clients (`4001`).
    pub control_channel_cap: usize,
    /// Bounded control-lane replay ring length per session.
    pub control_replay_ring_len: usize,
    /// Maximum individual `PacketPulse` entries emitted per visual batch before aggregating.
    pub max_pulses_per_batch: usize,
    /// Maximum discrete events executed during one 25ms runtime tick.
    pub max_events_per_tick: u64,
    /// Deterministic quantized control-tick grid in virtual nanoseconds for live mutations.
    pub control_quantum_ns: u64,
    /// Idle session eviction timeout.
    pub session_idle_timeout: Duration,
    /// How frequently the session manager sweeps idle sessions.
    pub idle_sweep_interval: Duration,
    /// Lifetime of single-use opaque WebSocket tickets.
    pub ws_ticket_ttl: Duration,
    /// Maximum simultaneous pending WS tickets.
    pub max_ws_tickets: usize,
    /// Timeout waiting for initial WS `Authenticate` frame.
    pub ws_auth_timeout: Duration,
    /// Maximum concurrent WebSocket connections per session.
    pub max_ws_per_session: usize,
    /// Timeout applied to individual REST requests.
    pub request_timeout: Duration,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            env: if cfg!(debug_assertions) {
                Environment::Development
            } else {
                Environment::Production
            },
            auth_mode: AuthMode::LocalGuest,
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 8080)),
            metrics_bind_addr: SocketAddr::from(([127, 0, 0, 1], 9090)),
            allowed_origins: vec![
                "http://localhost:3000".to_string(),
                "http://127.0.0.1:3000".to_string(),
            ],
            cookie_secure: false,
            data_dir: PathBuf::from("./data/local-guest"),
            max_sessions: 128,
            max_sessions_per_owner: 16,
            max_guests: 10_000,
            max_saved_projects_per_owner: 64,
            max_body_bytes: 2 * 1024 * 1024,
            session_inbox_capacity: 128,
            control_channel_cap: 256,
            control_replay_ring_len: 2_048,
            max_pulses_per_batch: 128,
            max_events_per_tick: 10_000,
            control_quantum_ns: 1_000_000, // 1 ms virtual grid
            session_idle_timeout: Duration::from_secs(30 * 60),
            idle_sweep_interval: Duration::from_secs(30),
            ws_ticket_ttl: Duration::from_secs(30),
            max_ws_tickets: 10_000,
            ws_auth_timeout: Duration::from_secs(5),
            max_ws_per_session: 16,
            request_timeout: Duration::from_secs(15),
        }
    }
}

impl ApiConfig {
    /// Load configuration from environment variables with strict fail-closed validation.
    pub fn from_env() -> Result<Self, ConfigError> {
        let mut cfg = Self::default();
        if let Ok(raw_env) = std::env::var("IMPERIUM_ENV") {
            cfg.env = match raw_env.trim().to_ascii_lowercase().as_str() {
                "dev" | "development" => Environment::Development,
                "prod" | "production" => Environment::Production,
                other => {
                    return Err(ConfigError::Invalid {
                        key: "IMPERIUM_ENV",
                        reason: format!("expected development|production, got `{other}`"),
                    });
                }
            };
        }

        let explicit_mode = std::env::var("IMPERIUM_AUTH_MODE")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        let firebase_project = std::env::var("FIREBASE_PROJECT_ID")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        cfg.auth_mode = resolve_auth_mode(
            cfg.env,
            explicit_mode.as_deref(),
            firebase_project.as_deref(),
        )?;

        if let Ok(raw) = std::env::var("IMPERIUM_BIND") {
            cfg.bind_addr = raw.trim().parse().map_err(|e| ConfigError::Invalid {
                key: "IMPERIUM_BIND",
                reason: format!("{e}"),
            })?;
        }
        if let Ok(raw) = std::env::var("IMPERIUM_METRICS_BIND") {
            cfg.metrics_bind_addr = raw.trim().parse().map_err(|e| ConfigError::Invalid {
                key: "IMPERIUM_METRICS_BIND",
                reason: format!("{e}"),
            })?;
        }
        if let Ok(raw) = std::env::var("IMPERIUM_ALLOWED_ORIGINS") {
            let origins: Vec<String> = raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if origins.iter().any(|o| o == "*") {
                return Err(ConfigError::Invalid {
                    key: "IMPERIUM_ALLOWED_ORIGINS",
                    reason: "wildcard `*` is disallowed with authenticated credentials".to_string(),
                });
            }
            if !origins.is_empty() {
                cfg.allowed_origins = origins;
            }
        }
        if let Ok(raw) = std::env::var("IMPERIUM_COOKIE_SECURE") {
            cfg.cookie_secure = match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" => true,
                "0" | "false" | "no" => false,
                other => {
                    return Err(ConfigError::Invalid {
                        key: "IMPERIUM_COOKIE_SECURE",
                        reason: format!("expected true|false, got `{other}`"),
                    });
                }
            };
        }
        if let Ok(raw) = std::env::var("IMPERIUM_DATA_DIR") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                cfg.data_dir = PathBuf::from(trimmed);
            }
        }
        if let Ok(raw) = std::env::var("IMPERIUM_MAX_SESSIONS") {
            cfg.max_sessions = raw.trim().parse().map_err(|e| ConfigError::Invalid {
                key: "IMPERIUM_MAX_SESSIONS",
                reason: format!("{e}"),
            })?;
        }
        if let Ok(raw) = std::env::var("IMPERIUM_IDLE_TIMEOUT_SECS") {
            let secs: u64 = raw.trim().parse().map_err(|e| ConfigError::Invalid {
                key: "IMPERIUM_IDLE_TIMEOUT_SECS",
                reason: format!("{e}"),
            })?;
            cfg.session_idle_timeout = Duration::from_secs(secs);
        }

        cfg.validate()?;
        Ok(cfg)
    }

    /// Validate invariants across config fields.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.allowed_origins.iter().any(|o| o.trim() == "*") {
            return Err(ConfigError::Invalid {
                key: "IMPERIUM_ALLOWED_ORIGINS",
                reason: "wildcard `*` is disallowed".to_string(),
            });
        }
        if matches!(self.auth_mode, AuthMode::Firebase { .. }) && !cfg!(feature = "firebase") {
            return Err(ConfigError::FirebaseFeatureDisabled);
        }
        if let AuthMode::Firebase { project_id } = &self.auth_mode
            && project_id.trim().is_empty()
        {
            return Err(ConfigError::Invalid {
                key: "FIREBASE_PROJECT_ID",
                reason: "project_id cannot be empty".to_string(),
            });
        }
        if self.max_sessions == 0 || self.max_sessions_per_owner == 0 {
            return Err(ConfigError::Invalid {
                key: "IMPERIUM_MAX_SESSIONS",
                reason: "must be >= 1".to_string(),
            });
        }
        if self.session_inbox_capacity == 0
            || self.control_channel_cap == 0
            || self.control_replay_ring_len == 0
        {
            return Err(ConfigError::Invalid {
                key: "session_inbox_capacity",
                reason: "bounded capacities must be >= 1".to_string(),
            });
        }
        Ok(())
    }
}

/// Resolve auth mode enforcing production fail-closed behavior.
pub fn resolve_auth_mode(
    env: Environment,
    explicit_mode: Option<&str>,
    firebase_project_id: Option<&str>,
) -> Result<AuthMode, ConfigError> {
    match explicit_mode {
        Some("local_guest") => Ok(AuthMode::LocalGuest),
        Some("firebase") => {
            let Some(project_id) = firebase_project_id.filter(|p| !p.trim().is_empty()) else {
                return Err(ConfigError::Invalid {
                    key: "FIREBASE_PROJECT_ID",
                    reason: "required when IMPERIUM_AUTH_MODE=firebase".to_string(),
                });
            };
            if !cfg!(feature = "firebase") {
                return Err(ConfigError::FirebaseFeatureDisabled);
            }
            Ok(AuthMode::Firebase {
                project_id: project_id.to_string(),
            })
        }
        Some(other) => Err(ConfigError::Invalid {
            key: "IMPERIUM_AUTH_MODE",
            reason: format!("expected local_guest|firebase, got `{other}`"),
        }),
        None => {
            if let Some(project_id) = firebase_project_id.filter(|p| !p.trim().is_empty()) {
                if !cfg!(feature = "firebase") {
                    return Err(ConfigError::FirebaseFeatureDisabled);
                }
                return Ok(AuthMode::Firebase {
                    project_id: project_id.to_string(),
                });
            }
            match env {
                Environment::Development => Ok(AuthMode::LocalGuest),
                Environment::Production => Err(ConfigError::FailClosedAuthRequired),
            }
        }
    }
}
