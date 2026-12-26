//! Versioned Axum REST router, dedicated Prometheus metrics router, and dual-lane WebSocket handler.

use crate::auth::{Authenticator, GUEST_COOKIE_NAME, Principal, WsTicketStore};
use crate::config::ApiConfig;
use crate::error::ApiError;
use crate::metrics::RuntimeMetrics;
use crate::session::{EventQuery, SessionManager, SubscriptionAttach};
use crate::storage::{LocalProjectStore, SavedProject};
use crate::wire::{
    ControlEvent, ControlMessage, LifecycleAction, WIRE_SCHEMA_VERSION, WS_CLOSE_RESYNC_REQUIRED,
    WsClientFrame, WsCommandPayload, WsServerFrame,
};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use imperium_core::{DeviceId, SimTime, Topology};
use imperium_engine::{SimEventKind, SimEventRecord, TopologyMutation};
use imperium_net::{ArpConfig, NetworkSnapshot, SwitchConfig};
use serde::{Deserialize, Serialize};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tower_http::cors::CorsLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;

/// Shared immutable handles passed to Axum handlers (never shared mutable simulation state).
#[derive(Clone)]
pub struct AppState {
    /// Server configuration.
    pub config: ApiConfig,
    /// Isolated per-session actor manager.
    pub sessions: SessionManager,
    /// Auth verifier (Local Guest or optional Firebase JWKS).
    pub auth: Authenticator,
    /// Single-use WebSocket ticket store.
    pub tickets: WsTicketStore,
    /// Atomic local JSON project persistence.
    pub storage: LocalProjectStore,
    /// Dedicated real application/runtime Prometheus metrics.
    pub metrics: RuntimeMetrics,
}

/// Build the public REST + WebSocket router (`/healthz`, `/readyz`, `/api/v1/...`).
///
/// Note: Prometheus `/metrics` is intentionally NOT mounted here — serve [`build_metrics_router`]
/// on a separate internal listener.
pub fn build_router(state: AppState) -> Result<Router, ApiError> {
    let mut allowed_origins = Vec::with_capacity(state.config.allowed_origins.len());
    for raw in &state.config.allowed_origins {
        let hv = HeaderValue::from_str(raw)
            .map_err(|_| ApiError::Internal(format!("invalid CORS origin `{raw}`")))?;
        allowed_origins.push(hv);
    }

    let cors = CorsLayer::new()
        .allow_origin(allowed_origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([AUTHORIZATION, CONTENT_TYPE])
        .allow_credentials(true);

    let max_body = state.config.max_body_bytes;
    let req_timeout = state.config.request_timeout;

    let api = Router::new()
        .route("/auth/guest", post(create_guest_session))
        .route("/auth/me", get(get_me))
        .route("/sessions", post(create_session).get(list_sessions))
        .route("/sessions/{id}", get(get_session).delete(delete_session))
        .route("/sessions/{id}/clone", post(clone_session))
        .route("/sessions/{id}/lifecycle", post(session_lifecycle))
        .route("/sessions/{id}/topology", post(replace_topology))
        .route("/sessions/{id}/mutations", post(schedule_mutation))
        .route("/sessions/{id}/cli", post(execute_cli))
        .route("/sessions/{id}/metrics", get(get_session_metrics))
        .route("/sessions/{id}/events", get(query_session_events))
        .route(
            "/sessions/{id}/snapshot",
            get(get_session_snapshot).post(load_session_snapshot),
        )
        .route("/sessions/{id}/ws-ticket", post(mint_ws_ticket))
        .route("/ws", get(ws_upgrade))
        .route("/projects", get(list_projects))
        .route(
            "/projects/{project_id}",
            put(put_project).get(get_project).delete(delete_project),
        );

    let router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .nest("/api/v1", api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            http_metrics_middleware,
        ))
        .layer(cors)
        .layer(DefaultBodyLimit::max(max_body))
        .layer(RequestBodyLimitLayer::new(max_body))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            req_timeout,
        ))
        .with_state(state);

    Ok(router)
}

/// Build the dedicated internal Prometheus metrics router (`GET /metrics`).
pub fn build_metrics_router(metrics: RuntimeMetrics) -> Router {
    Router::new()
        .route("/metrics", get(prometheus_metrics))
        .with_state(metrics)
}

async fn http_metrics_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .unwrap_or("unmatched")
        .to_string();
    let started = Instant::now();
    let resp = next.run(req).await;
    let status = resp.status().as_u16().to_string();
    state
        .metrics
        .http_requests_total
        .with_label_values(&[&method, &route, &status])
        .inc();
    state
        .metrics
        .http_request_duration_seconds
        .with_label_values(&[&method, &route])
        .observe(started.elapsed().as_secs_f64());
    resp
}

async fn prometheus_metrics(State(metrics): State<RuntimeMetrics>) -> Response {
    match metrics.render_text() {
        Ok(body) => (
            StatusCode::OK,
            [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
            body,
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, "failed to encode Prometheus metrics");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to encode metrics",
            )
                .into_response()
        }
    }
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

async fn readyz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({ "status": "ready" })),
    )
}

// -----------------------------------------------------------------------------
// Auth endpoints
// -----------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct AuthMeResponse {
    v: u32,
    principal_id: String,
    is_guest: bool,
    mode: &'static str,
}

async fn create_guest_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, ApiError> {
    Authenticator::reject_spoofed_dev_bypass(&headers, &uri)?;
    if state.auth.mode_label() != "local_guest" {
        return Err(ApiError::Forbidden(
            "guest session minting is disabled in Firebase mode".to_string(),
        ));
    }

    // Reuse existing valid guest cookie if present.
    if let Ok(principal) = state.auth.authenticate(&headers, &uri).await {
        let body = AuthMeResponse {
            v: WIRE_SCHEMA_VERSION,
            principal_id: principal.id,
            is_guest: true,
            mode: "local_guest",
        };
        return Ok((StatusCode::OK, Json(body)).into_response());
    }

    let (raw_token, principal) = state.auth.guests().mint().await?;
    let secure_attr = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let cookie =
        format!("{GUEST_COOKIE_NAME}={raw_token}; HttpOnly; SameSite=Lax; Path=/{secure_attr}");
    let cookie_val = HeaderValue::from_str(&cookie)
        .map_err(|e| ApiError::Internal(format!("invalid cookie header: {e}")))?;

    let body = AuthMeResponse {
        v: WIRE_SCHEMA_VERSION,
        principal_id: principal.id,
        is_guest: true,
        mode: "local_guest",
    };
    let mut resp = (StatusCode::CREATED, Json(body)).into_response();
    resp.headers_mut().insert(SET_COOKIE, cookie_val);
    Ok(resp)
}

async fn get_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Json<AuthMeResponse>, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    Ok(Json(AuthMeResponse {
        v: WIRE_SCHEMA_VERSION,
        principal_id: principal.id,
        is_guest: principal.is_guest,
        mode: state.auth.mode_label(),
    }))
}

// -----------------------------------------------------------------------------
// Session endpoints
// -----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct CreateSessionRequest {
    topology: Topology,
    #[serde(default = "default_seed")]
    seed: u64,
    #[serde(default)]
    switch_config: SwitchConfig,
    #[serde(default)]
    arp_config: ArpConfig,
}

const fn default_seed() -> u64 {
    1
}

async fn create_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Json(req): Json<CreateSessionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let detail = state
        .sessions
        .create_session(
            &principal.id,
            req.topology,
            req.seed,
            req.switch_config,
            req.arp_config,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let sessions = state.sessions.list_owned(&principal.id).await?;
    Ok(Json(serde_json::json!({
        "v": WIRE_SCHEMA_VERSION,
        "sessions": sessions,
    })))
}

async fn get_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    Ok(Json(handle.detail().await?))
}

async fn delete_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    state.sessions.delete_owned(&principal.id, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clone_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let detail = state.sessions.clone_session(&principal.id, &id).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn session_lifecycle(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Json(action): Json<LifecycleAction>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    let summary = handle.lifecycle(None, action).await?;
    Ok(Json(summary))
}

#[derive(Debug, Deserialize)]
struct ReplaceTopologyRequest {
    topology: Topology,
    seed: Option<u64>,
}

async fn replace_topology(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Json(req): Json<ReplaceTopologyRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    let detail = handle.replace_topology(req.topology, req.seed).await?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize)]
struct ScheduleMutationRequest {
    at_ns: Option<SimTime>,
    mutation: TopologyMutation,
}

async fn schedule_mutation(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Json(req): Json<ScheduleMutationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    let scheduled_at = handle
        .schedule_mutation(None, req.at_ns, req.mutation)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({
            "v": WIRE_SCHEMA_VERSION,
            "scheduled_at_ns": scheduled_at.as_nanos(),
        })),
    ))
}

#[derive(Debug, Deserialize)]
struct CliRequest {
    device_id: DeviceId,
    line: String,
}

async fn execute_cli(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Json(req): Json<CliRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    let res = handle.execute_cli(None, req.device_id, req.line).await?;
    Ok(Json(res))
}

async fn get_session_metrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    Ok(Json(handle.telemetry().await?))
}

async fn query_session_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<EventQuery>,
) -> Result<Response, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    let format = query
        .format
        .as_deref()
        .unwrap_or("json")
        .to_ascii_lowercase();
    let events = handle.query_events(query).await?;
    match format.as_str() {
        "json" => Ok(Json(serde_json::json!({
            "v": WIRE_SCHEMA_VERSION,
            "events": events,
        }))
        .into_response()),
        "csv" => {
            let csv = render_events_csv(&events);
            Ok((
                StatusCode::OK,
                [
                    (CONTENT_TYPE, "text/csv; charset=utf-8"),
                    (
                        axum::http::header::CONTENT_DISPOSITION,
                        "attachment; filename=\"imperium-events.csv\"",
                    ),
                ],
                csv,
            )
                .into_response())
        }
        other => Err(ApiError::BadRequest(format!(
            "unsupported export format `{other}`; expected json|csv"
        ))),
    }
}

async fn get_session_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    Ok(Json(handle.snapshot().await?))
}

async fn load_session_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Json(snapshot): Json<NetworkSnapshot>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let handle = state.sessions.get_owned(&principal.id, &id).await?;
    Ok(Json(handle.load_snapshot(snapshot).await?))
}

// -----------------------------------------------------------------------------
// Local Guest saved projects
// -----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct PutProjectRequest {
    name: String,
    #[serde(default = "default_seed")]
    seed: u64,
    topology: Topology,
}

async fn list_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let projects = state.storage.list(&principal.id).await?;
    Ok(Json(serde_json::json!({
        "v": WIRE_SCHEMA_VERSION,
        "projects": projects,
    })))
}

async fn put_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(project_id): Path<String>,
    Json(req): Json<PutProjectRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let proj = SavedProject {
        id: project_id,
        owner_id: principal.id,
        name: req.name,
        seed: req.seed,
        topology: req.topology,
        updated_at_epoch_s: now_s,
    };
    state.storage.put(&proj).await?;
    Ok((StatusCode::OK, Json(proj)))
}

async fn get_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(project_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let proj = state.storage.get(&principal.id, &project_id).await?;
    Ok(Json(proj))
}

async fn delete_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(project_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    state.storage.delete(&principal.id, &project_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// -----------------------------------------------------------------------------
// WebSocket ticket + dual-lane handler
// -----------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct WsTicketResponse {
    v: u32,
    ticket: String,
    expires_in_secs: u64,
}

async fn mint_ws_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let principal = state.auth.authenticate(&headers, &uri).await?;
    let _handle = state.sessions.get_owned(&principal.id, &id).await?;
    let ticket = state.tickets.mint(principal, id).await?;
    Ok((
        StatusCode::CREATED,
        Json(WsTicketResponse {
            v: WIRE_SCHEMA_VERSION,
            ticket,
            expires_in_secs: state.config.ws_ticket_ttl.as_secs(),
        }),
    ))
}

async fn ws_upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    Authenticator::reject_spoofed_dev_bypass(&headers, &uri)?;
    Authenticator::reject_ws_query_credentials(&uri)?;
    let max_frame = state.config.max_body_bytes.min(256 * 1024);
    Ok(ws
        .max_message_size(max_frame)
        .max_frame_size(max_frame)
        .on_upgrade(move |socket| handle_ws_connection(state, socket)))
}

async fn handle_ws_connection(state: AppState, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();

    // 1. Wait for initial Authenticate frame containing single-use opaque ticket.
    let auth_msg = match tokio::time::timeout(state.config.ws_auth_timeout, stream.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => text,
        _ => {
            let _ = sink
                .send(Message::Close(Some(CloseFrame {
                    code: 4401,
                    reason: "Authentication timeout".into(),
                })))
                .await;
            return;
        }
    };

    let Ok(WsClientFrame::Authenticate {
        ticket,
        session_epoch,
        last_seq,
    }) = serde_json::from_str::<WsClientFrame>(&auth_msg)
    else {
        let _ = sink
            .send(Message::Close(Some(CloseFrame {
                code: 4401,
                reason: "First frame must be Authenticate".into(),
            })))
            .await;
        return;
    };

    let (principal, session_id): (Principal, String) = match state.tickets.redeem(&ticket).await {
        Ok(pair) => pair,
        Err(_) => {
            let _ = sink
                .send(Message::Close(Some(CloseFrame {
                    code: 4401,
                    reason: "Invalid or expired ticket".into(),
                })))
                .await;
            return;
        }
    };

    let handle = match state.sessions.get_owned(&principal.id, &session_id).await {
        Ok(h) => h,
        Err(_) => {
            let _ = sink
                .send(Message::Close(Some(CloseFrame {
                    code: 4404,
                    reason: "Session not found".into(),
                })))
                .await;
            return;
        }
    };

    let Ok(_ws_guard) = handle.try_acquire_ws_slot() else {
        let _ = sink
            .send(Message::Close(Some(CloseFrame {
                code: 4429,
                reason: "Session WS limit reached".into(),
            })))
            .await;
        return;
    };

    // 2. Atomically attach replay-or-snapshot + live channels inside session actor.
    let SubscriptionAttach {
        session_id,
        session_epoch: current_epoch,
        current_seq,
        replayed,
        replay_messages,
        full_snapshot,
        mut control_rx,
        mut visual_rx,
        mut telemetry_rx,
        initial_telemetry,
    } = match handle.subscribe(session_epoch, last_seq).await {
        Ok(a) => a,
        Err(_) => {
            let _ = sink
                .send(Message::Close(Some(CloseFrame {
                    code: 4404,
                    reason: "Session closed".into(),
                })))
                .await;
            return;
        }
    };

    if send_ws_frame(
        &mut sink,
        &state.metrics,
        "control",
        &WsServerFrame::Authenticated {
            v: WIRE_SCHEMA_VERSION,
            session_id,
            session_epoch: current_epoch,
            seq: current_seq,
            replayed,
        },
    )
    .await
    .is_err()
    {
        return;
    }

    if let Some(snap_msg) = full_snapshot
        && send_ws_frame(
            &mut sink,
            &state.metrics,
            "control",
            &WsServerFrame::Control(Box::new(snap_msg)),
        )
        .await
        .is_err()
    {
        return;
    }
    for msg in replay_messages {
        if send_ws_frame(
            &mut sink,
            &state.metrics,
            "control",
            &WsServerFrame::Control(Box::new(msg)),
        )
        .await
        .is_err()
        {
            return;
        }
    }
    if send_ws_frame(
        &mut sink,
        &state.metrics,
        "telemetry",
        &WsServerFrame::Telemetry(initial_telemetry),
    )
    .await
    .is_err()
    {
        return;
    }

    // 3. Dual-lane streaming loop (reliable control vs lossy visual vs conflated telemetry).
    loop {
        tokio::select! {
            ctrl = control_rx.recv() => {
                match ctrl {
                    Ok(msg) => {
                        if send_ws_frame(&mut sink, &state.metrics, "control", &WsServerFrame::Control(Box::new(msg))).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        state.metrics.ws_control_resyncs_total.inc();
                        let _ = sink.send(Message::Close(Some(CloseFrame {
                            code: WS_CLOSE_RESYNC_REQUIRED,
                            reason: "ResyncRequired".into(),
                        }))).await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            vis = visual_rx.recv() => {
                match vis {
                    Ok(batch) => {
                        if send_ws_frame(&mut sink, &state.metrics, "visual", &WsServerFrame::PacketBatch(batch)).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        state.metrics.ws_visual_drops_total.inc_by(skipped);
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            tel = telemetry_rx.changed() => {
                if tel.is_err() {
                    break;
                }
                let latest = telemetry_rx.borrow().clone();
                if send_ws_frame(&mut sink, &state.metrics, "telemetry", &WsServerFrame::Telemetry(latest)).await.is_err() {
                    break;
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(frame) = serde_json::from_str::<WsClientFrame>(&text) {
                            match frame {
                                WsClientFrame::Ping { ts } => {
                                    if send_ws_frame(&mut sink, &state.metrics, "control", &WsServerFrame::Pong { ts }).await.is_err() {
                                        break;
                                    }
                                }
                                WsClientFrame::Command { request_id, command } => {
                                    let res = match command {
                                        WsCommandPayload::Lifecycle(action) => handle.lifecycle(request_id.clone(), action).await.map(|_| ()),
                                        WsCommandPayload::ScheduleMutation { at_ns, mutation } => handle.schedule_mutation(request_id.clone(), at_ns, mutation).await.map(|_| ()),
                                        WsCommandPayload::Cli { device_id, line } => handle.execute_cli(request_id.clone(), device_id, line).await.map(|_| ()),
                                    };
                                    if let Err(err) = res {
                                        let (_, code, msg) = err.into_parts();
                                        let rej = ControlMessage {
                                            v: WIRE_SCHEMA_VERSION,
                                            session_epoch: current_epoch,
                                            seq: 0,
                                            event: ControlEvent::CommandRejected {
                                                request_id,
                                                code: code.to_string(),
                                                message: msg,
                                            },
                                        };
                                        let _ = send_ws_frame(&mut sink, &state.metrics, "control", &WsServerFrame::Control(Box::new(rej))).await;
                                    }
                                }
                                WsClientFrame::Authenticate { .. } => {
                                    let _ = sink.send(Message::Close(Some(CloseFrame {
                                        code: 4400,
                                        reason: "Already authenticated".into(),
                                    }))).await;
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

async fn send_ws_frame(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    metrics: &RuntimeMetrics,
    lane: &'static str,
    frame: &WsServerFrame,
) -> Result<(), ()> {
    let json = serde_json::to_string(frame).map_err(|_| ())?;
    sink.send(Message::Text(json.into()))
        .await
        .map_err(|_| ())?;
    metrics
        .ws_messages_sent_total
        .with_label_values(&[lane])
        .inc();
    Ok(())
}

// -----------------------------------------------------------------------------
// CSV export (RFC 4180 + formula-injection neutralization)
// -----------------------------------------------------------------------------

fn render_events_csv(events: &[SimEventRecord]) -> String {
    let mut out = String::from(
        "event_id,sim_time_ns,kind,packet_id,device_id,link_id,state,drop_reason,detail\n",
    );
    for rec in events {
        let (kind, pkt, dev, link, state, drop, detail) = match &rec.kind {
            SimEventKind::PacketLifecycle {
                packet_id,
                link_id,
                device_id,
                state,
                arrival_time: _,
                drop_reason,
            } => (
                "packet_lifecycle",
                packet_id.0.to_string(),
                device_id.map(|d| d.0.to_string()).unwrap_or_default(),
                link_id.map(|l| l.0.to_string()).unwrap_or_default(),
                format!("{state:?}"),
                drop_reason.map(|r| format!("{r:?}")).unwrap_or_default(),
                String::new(),
            ),
            SimEventKind::MutationApplied { mutation } => (
                "mutation_applied",
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                format!("{mutation:?}"),
            ),
            SimEventKind::MutationRejected { mutation, reason } => (
                "mutation_rejected",
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                format!("{mutation:?}: {reason}"),
            ),
            SimEventKind::ControlTimerFired { device_id, tag } => (
                "control_timer_fired",
                String::new(),
                device_id.0.to_string(),
                String::new(),
                String::new(),
                String::new(),
                tag.clone(),
            ),
        };
        let fields = [
            rec.id.0.to_string(),
            rec.time.as_nanos().to_string(),
            kind.to_string(),
            pkt,
            dev,
            link,
            state,
            drop,
            detail,
        ];
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape(field));
        }
        out.push('\n');
    }
    out
}

fn csv_escape(raw: &str) -> String {
    let needs_formula_guard = raw.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let neutralized = if needs_formula_guard {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if neutralized.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}
