//! Authoritative Axum REST API, dual-lane WebSocket runtime, isolated session actors,
//! Local Guest / optional Firebase JWKS auth, and dedicated Prometheus runtime metrics.

pub mod auth;
pub mod config;
pub mod error;
pub mod metrics;
pub mod routes;
pub mod session;
pub mod storage;
pub mod wire;

pub use auth::{Authenticator, GUEST_COOKIE_NAME, GuestStore, Principal, WsTicketStore};
pub use config::{ApiConfig, AuthMode, ConfigError, Environment, resolve_auth_mode};
pub use error::{ApiError, ErrorBody, ErrorEnvelope};
pub use metrics::RuntimeMetrics;
pub use routes::{AppState, build_metrics_router, build_router};
pub use session::{
    EventQuery, SessionDetail, SessionHandle, SessionManager, SessionSummary, SubscriptionAttach,
};
pub use storage::{LocalProjectStore, SavedProject, SavedProjectSummary, validate_safe_id};
pub use wire::{
    AggregatedPulse, ControlEvent, ControlMessage, LifecycleAction, PacketBatch, PacketPulse,
    PlayState, TelemetrySnapshot, WIRE_SCHEMA_VERSION, WS_CLOSE_RESYNC_REQUIRED, WsClientFrame,
    WsCommandPayload, WsServerFrame,
};

/// Build a fully initialized [`AppState`] from [`ApiConfig`].
pub async fn init_app_state(config: ApiConfig) -> Result<AppState, ApiError> {
    config
        .validate()
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let metrics = RuntimeMetrics::new()
        .map_err(|e| ApiError::Internal(format!("metrics registry init failed: {e}")))?;
    let storage = LocalProjectStore::new(&config);
    let guests = GuestStore::load(&config, storage.clone()).await?;
    let auth = Authenticator::new(config.auth_mode.clone(), guests)?;
    let tickets = WsTicketStore::new(config.ws_ticket_ttl, config.max_ws_tickets);
    let sessions = SessionManager::new(config.clone(), metrics.clone());
    Ok(AppState {
        config,
        sessions,
        auth,
        tickets,
        storage,
        metrics,
    })
}
