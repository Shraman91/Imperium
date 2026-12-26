//! Integration tests for `imperium-api`: auth/spoof rejection, session isolation,
//! limits, local persistence, dual-lane WebSocket replay/resync, aggregation, CSV export,
//! and strict Prometheus vs simulated metrics separation.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use imperium_api::{
    ApiConfig, AuthMode, ConfigError, Environment, LifecycleAction, PlayState,
    WS_CLOSE_RESYNC_REQUIRED, WsClientFrame, WsCommandPayload, WsServerFrame, build_metrics_router,
    build_router, init_app_state, resolve_auth_mode,
};
use imperium_core::{
    DeviceConfig, DeviceId, DeviceKind, InterfaceConfig, InterfaceId, LinkConfig, LinkEndpoint,
    LinkId, ResourceLimits, SimTime, Topology,
};
use imperium_engine::TopologyMutation;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tower::ServiceExt;
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("imperium-api-test-{}", Uuid::new_v4()));
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn test_config(data_dir: PathBuf) -> ApiConfig {
    ApiConfig {
        env: Environment::Development,
        auth_mode: AuthMode::LocalGuest,
        data_dir,
        max_sessions: 16,
        max_sessions_per_owner: 4,
        max_pulses_per_batch: 2,
        ..ApiConfig::default()
    }
}

fn make_lan_topology() -> Result<Topology, Box<dyn std::error::Error>> {
    let mut topo = Topology::new(ResourceLimits::default())?;
    let make_if = |id: u32,
                   name: &str,
                   mac: &str,
                   ip: Option<&str>|
     -> Result<InterfaceConfig, Box<dyn std::error::Error>> {
        Ok(InterfaceConfig {
            id: InterfaceId(id),
            name: name.to_string(),
            mac: mac.parse()?,
            ipv4: ip.map(str::parse).transpose()?,
            default_gateway: None,
            admin_up: true,
        })
    };
    let make_dev = |id: u32, name: &str, kind: DeviceKind, ifaces: Vec<InterfaceConfig>| {
        let mut interfaces = BTreeMap::new();
        for i in ifaces {
            interfaces.insert(i.id, i);
        }
        DeviceConfig {
            id: DeviceId(id),
            name: name.to_string(),
            kind,
            processing_delay_ns: 0,
            buffer_capacity_packets: 64,
            buffer_capacity_bytes: 65_536,
            admin_up: true,
            interfaces,
        }
    };
    topo.add_device(make_dev(
        1,
        "client-a",
        DeviceKind::Client,
        vec![make_if(
            1,
            "eth0",
            "02:00:00:00:01:01",
            Some("10.0.1.10/24"),
        )?],
    ))?;
    topo.add_device(make_dev(
        2,
        "server-b",
        DeviceKind::Server,
        vec![make_if(
            1,
            "eth0",
            "02:00:00:00:02:01",
            Some("10.0.1.20/24"),
        )?],
    ))?;
    topo.add_device(make_dev(
        10,
        "sw-1",
        DeviceKind::Switch,
        vec![
            make_if(1, "p1", "02:00:00:00:10:01", None)?,
            make_if(2, "p2", "02:00:00:00:10:02", None)?,
        ],
    ))?;
    let mk_link = |id: u32, ad: u32, ai: u32, bd: u32, bi: u32| LinkConfig {
        id: LinkId(id),
        a: LinkEndpoint {
            device_id: DeviceId(ad),
            interface_id: InterfaceId(ai),
        },
        b: LinkEndpoint {
            device_id: DeviceId(bd),
            interface_id: InterfaceId(bi),
        },
        bandwidth_bps: 100_000_000,
        propagation_delay_ns: SimTime::from_millis(2).as_nanos(),
        max_jitter_ns: 0,
        loss_ppm: 0,
        queue_capacity_packets: 64,
        queue_capacity_bytes: 131_072,
        admin_up: true,
    };
    topo.add_link(mk_link(1, 1, 1, 10, 1))?;
    topo.add_link(mk_link(2, 2, 1, 10, 2))?;
    Ok(topo)
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> Result<(StatusCode, axum::http::HeaderMap, String), Box<dyn std::error::Error>> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&b)?))?
    } else {
        builder.body(Body::empty())?
    };
    let resp = app.clone().oneshot(req).await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await?;
    Ok((status, headers, String::from_utf8(bytes.to_vec())?))
}

async fn mint_guest(app: &axum::Router) -> Result<(String, String), Box<dyn std::error::Error>> {
    let (status, headers, body) =
        send_json(app, Method::POST, "/api/v1/auth/guest", None, None).await?;
    assert_eq!(status, StatusCode::CREATED);
    let set_cookie = headers
        .get(header::SET_COOKIE)
        .ok_or("missing set-cookie")?
        .to_str()?;
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    let cookie_pair = set_cookie
        .split(';')
        .next()
        .ok_or("malformed set-cookie")?
        .to_string();
    let parsed: Value = serde_json::from_str(&body)?;
    let pid = parsed["principal_id"]
        .as_str()
        .ok_or("missing principal_id")?
        .to_string();
    Ok((cookie_pair, pid))
}

#[test]
fn production_fail_closed_and_config_validation() -> TestResult {
    assert!(matches!(
        resolve_auth_mode(Environment::Production, None, None),
        Err(ConfigError::FailClosedAuthRequired)
    ));
    assert_eq!(
        resolve_auth_mode(Environment::Production, Some("local_guest"), None)?,
        AuthMode::LocalGuest
    );
    assert!(matches!(
        resolve_auth_mode(Environment::Production, Some("firebase"), Some("demo-proj")),
        Err(ConfigError::FirebaseFeatureDisabled)
    ));
    let bad = ApiConfig {
        allowed_origins: vec!["*".to_string()],
        ..ApiConfig::default()
    };
    assert!(bad.validate().is_err());
    Ok(())
}

#[tokio::test]
async fn auth_rejects_spoofed_dev_bypass_and_enforces_ownership_and_storage_safety() -> TestResult {
    let tmp = TempDirGuard::new();
    let cfg = test_config(tmp.0.clone());
    let state = init_app_state(cfg).await?;
    let app = build_router(state)?;

    // Unauthenticated call fails.
    let (status, _, _) = send_json(&app, Method::GET, "/api/v1/sessions", None, None).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Spoofable dev headers / query strings are rejected outright.
    let spoof_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/auth/me")
        .header(header::AUTHORIZATION, "Bearer dev:alice")
        .body(Body::empty())?;
    assert_eq!(
        app.clone().oneshot(spoof_req).await?.status(),
        StatusCode::UNAUTHORIZED
    );

    let (status, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/auth/me?devUser=alice",
        None,
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/auth/guest?dev_user=bob",
        None,
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Mint two isolated guests.
    let (cookie_a, _pid_a) = mint_guest(&app).await?;
    let (cookie_b, _pid_b) = mint_guest(&app).await?;
    let raw_token_a = cookie_a.split('=').nth(1).ok_or("missing cookie value")?;
    let guest_disk = tokio::fs::read_to_string(tmp.0.join("_guests.json")).await?;
    assert!(
        !guest_disk.contains(raw_token_a),
        "plaintext guest token must never be persisted"
    );

    // Guest A creates a session; Guest B cannot inspect, mutate, delete, clone, or get WS ticket.
    let topo = make_lan_topology()?;
    let (status, _, body) = send_json(
        &app,
        Method::POST,
        "/api/v1/sessions",
        Some(&cookie_a),
        Some(json!({ "topology": topo, "seed": 7 })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let sid = serde_json::from_str::<Value>(&body)?["id"]
        .as_str()
        .ok_or("missing session id")?
        .to_string();

    for (method, path) in [
        (Method::GET, format!("/api/v1/sessions/{sid}")),
        (Method::DELETE, format!("/api/v1/sessions/{sid}")),
        (Method::POST, format!("/api/v1/sessions/{sid}/clone")),
        (Method::POST, format!("/api/v1/sessions/{sid}/ws-ticket")),
        (Method::GET, format!("/api/v1/sessions/{sid}/metrics")),
    ] {
        let (st, _, _) = send_json(&app, method, &path, Some(&cookie_b), None).await?;
        assert_eq!(
            st,
            StatusCode::NOT_FOUND,
            "path {path} leaked across owners"
        );
    }

    // Local project CRUD + traversal rejection + owner isolation.
    let (st, _, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/projects/lab-01",
        Some(&cookie_a),
        Some(json!({ "name": "Lab 01", "seed": 9, "topology": topo })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json(
        &app,
        Method::PUT,
        "/api/v1/projects/bad..id",
        Some(&cookie_a),
        Some(json!({ "name": "Bad", "seed": 1, "topology": topo })),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, _) = send_json(
        &app,
        Method::GET,
        "/api/v1/projects/lab-01",
        Some(&cookie_b),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, list_body) =
        send_json(&app, Method::GET, "/api/v1/projects", Some(&cookie_a), None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&list_body)?["projects"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    Ok(())
}

#[tokio::test]
async fn session_isolation_limits_topology_conflict_clone_and_csv() -> TestResult {
    let tmp = TempDirGuard::new();
    let mut cfg = test_config(tmp.0.clone());
    cfg.max_sessions_per_owner = 3;
    let state = init_app_state(cfg).await?;
    let app = build_router(state.clone())?;
    let (cookie, _) = mint_guest(&app).await?;
    let topo = make_lan_topology()?;

    let create = |seed: u64| {
        let app = app.clone();
        let cookie = cookie.clone();
        let topo = topo.clone();
        async move {
            let (st, _, body) = send_json(
                &app,
                Method::POST,
                "/api/v1/sessions",
                Some(&cookie),
                Some(json!({ "topology": topo, "seed": seed })),
            )
            .await?;
            Ok::<_, Box<dyn std::error::Error>>((st, body))
        }
    };

    let (st_a, body_a) = create(100).await?;
    let (st_b, body_b) = create(100).await?;
    assert_eq!(st_a, StatusCode::CREATED);
    assert_eq!(st_b, StatusCode::CREATED);
    let sid_a = serde_json::from_str::<Value>(&body_a)?["id"]
        .as_str()
        .ok_or("missing sid_a")?
        .to_string();
    let sid_b = serde_json::from_str::<Value>(&body_b)?["id"]
        .as_str()
        .ok_or("missing sid_b")?
        .to_string();

    // Clone creates session #3; session #4 hits per-owner cap (429).
    let (st_c, _, body_c) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_b}/clone"),
        Some(&cookie),
        None,
    )
    .await?;
    assert_eq!(st_c, StatusCode::CREATED);
    let _sid_c = serde_json::from_str::<Value>(&body_c)?["id"]
        .as_str()
        .ok_or("missing sid_c")?
        .to_string();
    let (st_over, _) = create(200).await?;
    assert_eq!(st_over, StatusCode::TOO_MANY_REQUESTS);

    // Cut link 1 in session A only; ping both A and B.
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_a}/mutations"),
        Some(&cookie),
        Some(json!({
            "at_ns": 0,
            "mutation": TopologyMutation::SetLinkAdminUp { link_id: LinkId(1), admin_up: false }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);

    for sid in [&sid_a, &sid_b] {
        let (st, _, _) = send_json(
            &app,
            Method::POST,
            &format!("/api/v1/sessions/{sid}/cli"),
            Some(&cookie),
            Some(json!({ "device_id": 1, "line": "ping 10.0.1.20 -c 1" })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = send_json(
            &app,
            Method::POST,
            &format!("/api/v1/sessions/{sid}/lifecycle"),
            Some(&cookie),
            Some(serde_json::to_value(LifecycleAction::Step { count: 100 })?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
    }

    // Session A dropped packets; Session B delivered packets cleanly!
    let (_, _, m_a) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/sessions/{sid_a}/metrics"),
        Some(&cookie),
        None,
    )
    .await?;
    let (_, _, m_b) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/sessions/{sid_b}/metrics"),
        Some(&cookie),
        None,
    )
    .await?;
    let ma: Value = serde_json::from_str(&m_a)?;
    let mb: Value = serde_json::from_str(&m_b)?;
    assert!(ma["packets_dropped"].as_u64().unwrap_or(0) >= 1);
    assert!(mb["packets_delivered"].as_u64().unwrap_or(0) >= 1);

    // Replacing topology while Paused returns 409 Conflict; works after Stop.
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_b}/lifecycle"),
        Some(&cookie),
        Some(serde_json::to_value(LifecycleAction::Pause)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_b}/topology"),
        Some(&cookie),
        Some(json!({ "topology": topo })),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_b}/lifecycle"),
        Some(&cookie),
        Some(serde_json::to_value(LifecycleAction::Stop)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/sessions/{sid_b}/topology"),
        Some(&cookie),
        Some(json!({ "topology": topo })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // CSV export & invalid format check.
    let (st, headers, csv) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/sessions/{sid_b}/events?format=csv&limit=50"),
        Some(&cookie),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.starts_with("text/csv"))
    );
    assert!(csv.starts_with("event_id,sim_time_ns,kind,"));
    let (st_bad, _, _) = send_json(
        &app,
        Method::GET,
        &format!("/api/v1/sessions/{sid_b}/events?format=xml"),
        Some(&cookie),
        None,
    )
    .await?;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST);

    state.sessions.shutdown_all().await;
    Ok(())
}

#[tokio::test]
async fn websocket_tickets_dual_lanes_replay_epoch_resync_aggregation_and_metrics_separation()
-> TestResult {
    let tmp = TempDirGuard::new();
    let cfg = test_config(tmp.0.clone());
    let state = init_app_state(cfg).await?;
    let api_app = build_router(state.clone())?;
    let metrics_app = build_metrics_router(state.metrics.clone());

    // Public API router must NOT expose /metrics.
    let (st, _, _) = send_json(&api_app, Method::GET, "/metrics", None, None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (cookie, _) = mint_guest(&api_app).await?;
    let topo = make_lan_topology()?;
    let (st, _, body) = send_json(
        &api_app,
        Method::POST,
        "/api/v1/sessions",
        Some(&cookie),
        Some(json!({ "topology": topo, "seed": 42 })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let sid = serde_json::from_str::<Value>(&body)?["id"]
        .as_str()
        .ok_or("missing sid")?
        .to_string();

    // Bind ephemeral API listener for real WS tests.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, api_app).await;
    });
    let ws_url = format!("ws://{addr}/api/v1/ws");

    // 1. Credentials in query string MUST be rejected before upgrade.
    let bad_url = format!("{ws_url}?ticket=deadbeef");
    assert!(connect_async(&bad_url).await.is_err());

    // 2. Mint single-use ticket and connect cleanly.
    let ticket_router = build_router(state.clone())?;
    let (st, _, tbody) = send_json(
        &ticket_router,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/ws-ticket"),
        Some(&cookie),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let ticket1 = serde_json::from_str::<Value>(&tbody)?["ticket"]
        .as_str()
        .ok_or("missing ticket")?
        .to_string();

    let (mut ws, _) = connect_async(&ws_url).await?;
    let auth_frame = serde_json::to_string(&WsClientFrame::Authenticate {
        ticket: ticket1.clone(),
        session_epoch: None,
        last_seq: None,
    })?;
    ws.send(WsMsg::Text(auth_frame.into())).await?;

    let mut initial_epoch = 0u64;
    let mut last_seq = 0u64;
    let mut saw_snapshot = false;
    for _ in 0..3 {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await?
            .ok_or("ws closed early")??;
        let WsMsg::Text(txt) = msg else { continue };
        let parsed: WsServerFrame = serde_json::from_str(&txt)?;
        match parsed {
            WsServerFrame::Authenticated {
                session_epoch,
                seq,
                replayed,
                ..
            } => {
                assert!(!replayed);
                initial_epoch = session_epoch;
                last_seq = seq;
            }
            WsServerFrame::Control(cm) => {
                if matches!(cm.event, imperium_api::ControlEvent::FullSnapshot { .. }) {
                    saw_snapshot = true;
                }
            }
            WsServerFrame::Telemetry(t) => assert_eq!(t.play_state, PlayState::Stopped),
            _ => {}
        }
    }
    assert!(saw_snapshot);

    // 3. Replaying the same single-use ticket fails with close 4401.
    let (mut ws_dup, _) = connect_async(&ws_url).await?;
    let dup_auth = serde_json::to_string(&WsClientFrame::Authenticate {
        ticket: ticket1,
        session_epoch: None,
        last_seq: None,
    })?;
    ws_dup.send(WsMsg::Text(dup_auth.into())).await?;
    let close_msg = tokio::time::timeout(Duration::from_secs(2), ws_dup.next())
        .await?
        .ok_or("expected close")??;
    assert!(matches!(close_msg, WsMsg::Close(Some(f)) if u16::from(f.code) == 4401));

    // 4. Send CLI ping + Step over WS; confirm PacketBatch aggregates beyond cap=2.
    ws.send(WsMsg::Text(
        serde_json::to_string(&WsClientFrame::Command {
            request_id: Some("r1".to_string()),
            command: WsCommandPayload::Cli {
                device_id: DeviceId(1),
                line: "ping 10.0.1.20 -c 1".to_string(),
            },
        })?
        .into(),
    ))
    .await?;
    ws.send(WsMsg::Text(
        serde_json::to_string(&WsClientFrame::Command {
            request_id: Some("r2".to_string()),
            command: WsCommandPayload::Lifecycle(LifecycleAction::Step { count: 80 }),
        })?
        .into(),
    ))
    .await?;

    let mut saw_aggregated = false;
    let mut saw_cli_ack = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && (!saw_aggregated || !saw_cli_ack) {
        if let Ok(Some(Ok(WsMsg::Text(txt)))) =
            tokio::time::timeout(Duration::from_millis(300), ws.next()).await
            && let Ok(frame) = serde_json::from_str::<WsServerFrame>(&txt)
        {
            match frame {
                WsServerFrame::Control(cm) => {
                    last_seq = cm.seq.max(last_seq);
                    if matches!(
                        cm.event,
                        imperium_api::ControlEvent::CommandAck {
                            request_id: Some(ref r),
                            ..
                        } if r == "r2"
                    ) {
                        saw_cli_ack = true;
                    }
                }
                WsServerFrame::PacketBatch(batch) => {
                    assert!(batch.packets.len() <= 2);
                    if !batch.aggregated.is_empty() {
                        saw_aggregated = true;
                    }
                }
                _ => {}
            }
        }
    }
    assert!(saw_cli_ack);
    assert!(
        saw_aggregated,
        "expected AggregatedPulse when events > cap=2"
    );
    ws.close(None).await?;

    // 5. Reconnect with fresh ticket at matching epoch & seq -> delta replay (replayed: true).
    let (st, _, t2body) = send_json(
        &ticket_router,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/ws-ticket"),
        Some(&cookie),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let ticket2 = serde_json::from_str::<Value>(&t2body)?["ticket"]
        .as_str()
        .ok_or("missing t2")?
        .to_string();

    // Generate 1 missed control event while disconnected.
    let _ = send_json(
        &ticket_router,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/lifecycle"),
        Some(&cookie),
        Some(serde_json::to_value(LifecycleAction::Pause)?),
    )
    .await?;

    let (mut ws2, _) = connect_async(&ws_url).await?;
    ws2.send(WsMsg::Text(
        serde_json::to_string(&WsClientFrame::Authenticate {
            ticket: ticket2,
            session_epoch: Some(initial_epoch),
            last_seq: Some(last_seq),
        })?
        .into(),
    ))
    .await?;
    let first = tokio::time::timeout(Duration::from_secs(2), ws2.next())
        .await?
        .ok_or("missing auth")??;
    let WsMsg::Text(txt) = first else {
        return Err("expected text frame".into());
    };
    let parsed: WsServerFrame = serde_json::from_str(&txt)?;
    assert!(matches!(
        parsed,
        WsServerFrame::Authenticated { replayed: true, .. }
    ));
    ws2.close(None).await?;

    // 6. Reset bumps session_epoch -> reconnecting with stale epoch returns FullSnapshot.
    let _ = send_json(
        &ticket_router,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/lifecycle"),
        Some(&cookie),
        Some(serde_json::to_value(LifecycleAction::Reset)?),
    )
    .await?;
    let (_, _, t3body) = send_json(
        &ticket_router,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/ws-ticket"),
        Some(&cookie),
        None,
    )
    .await?;
    let ticket3 = serde_json::from_str::<Value>(&t3body)?["ticket"]
        .as_str()
        .ok_or("missing t3")?
        .to_string();
    let (mut ws3, _) = connect_async(&ws_url).await?;
    ws3.send(WsMsg::Text(
        serde_json::to_string(&WsClientFrame::Authenticate {
            ticket: ticket3,
            session_epoch: Some(initial_epoch),
            last_seq: Some(last_seq),
        })?
        .into(),
    ))
    .await?;
    let first3 = tokio::time::timeout(Duration::from_secs(2), ws3.next())
        .await?
        .ok_or("missing auth3")??;
    let WsMsg::Text(txt3) = first3 else {
        return Err("expected text".into());
    };
    assert!(matches!(
        serde_json::from_str::<WsServerFrame>(&txt3)?,
        WsServerFrame::Authenticated {
            replayed: false,
            session_epoch,
            ..
        } if session_epoch == initial_epoch + 1
    ));
    ws3.close(None).await?;

    // 7. Scrape dedicated Prometheus /metrics and verify zero simulated/unbounded labels.
    let (st, _, prom) = send_json(&metrics_app, Method::GET, "/metrics", None, None).await?;
    assert_eq!(st, StatusCode::OK);
    for expected in [
        "imperium_http_requests_total",
        "imperium_sim_sessions_active",
        "imperium_sim_tick_duration_seconds",
        "imperium_ws_messages_sent_total",
    ] {
        assert!(prom.contains(expected), "missing metric {expected}");
    }
    for forbidden in [
        "session_id=",
        "packet_id=",
        "link_id=",
        "user_id=",
        "avg_latency",
        "drops_by_reason",
        "arp_requests",
        "dns_queries",
        "tcp_retransmissions",
        "imperium_sim_ping_rtt",
        "_pdr",
    ] {
        assert!(
            !prom.contains(forbidden),
            "forbidden simulated/unbounded token `{forbidden}` leaked into Prometheus /metrics"
        );
    }
    // Keep WS close constant referenced & clean.
    assert_eq!(WS_CLOSE_RESYNC_REQUIRED, 4001);

    server.abort();
    state.sessions.shutdown_all().await;
    Ok(())
}

#[tokio::test]
async fn slow_consumer_control_ring_eviction_and_resync_4001_and_ws_cap() -> TestResult {
    let tmp = TempDirGuard::new();
    let mut cfg = test_config(tmp.0.clone());
    cfg.control_channel_cap = 2;
    cfg.control_replay_ring_len = 4;
    cfg.max_ws_per_session = 1;
    let state = init_app_state(cfg).await?;
    let api_app = build_router(state.clone())?;
    let (cookie, _) = mint_guest(&api_app).await?;
    let topo = make_lan_topology()?;

    let (st, _, body) = send_json(
        &api_app,
        Method::POST,
        "/api/v1/sessions",
        Some(&cookie),
        Some(json!({ "topology": topo, "seed": 5 })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let sid = serde_json::from_str::<Value>(&body)?["id"]
        .as_str()
        .ok_or("missing sid")?
        .to_string();

    // Emit more control events than the replay ring (4) holds.
    for _ in 0..8 {
        let (st, _, _) = send_json(
            &api_app,
            Method::POST,
            &format!("/api/v1/sessions/{sid}/lifecycle"),
            Some(&cookie),
            Some(serde_json::to_value(LifecycleAction::Pause)?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
    }

    // Reconnecting with evicted seq=1 falls back to FullSnapshot (replayed: false).
    let (_, _, me_body) = send_json(
        &api_app,
        Method::GET,
        "/api/v1/auth/me",
        Some(&cookie),
        None,
    )
    .await?;
    let me_json: Value = serde_json::from_str(&me_body)?;
    let pid = me_json["principal_id"].as_str().ok_or("missing pid")?;
    let handle = state.sessions.get_owned(pid, &sid).await?;
    let sub1 = handle.subscribe(Some(1), Some(1)).await?;
    assert!(!sub1.replayed);
    assert!(sub1.full_snapshot.is_some());

    // Enforce max_ws_per_session = 1.
    let _slot = handle.try_acquire_ws_slot()?;
    assert!(handle.try_acquire_ws_slot().is_err());
    drop(_slot);

    // Overflow control broadcast channel (> 256) on a live WS client -> server closes with 4001.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let srv_app = api_app.clone();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, srv_app).await;
    });
    let (_, _, tbody) = send_json(
        &api_app,
        Method::POST,
        &format!("/api/v1/sessions/{sid}/ws-ticket"),
        Some(&cookie),
        None,
    )
    .await?;
    let ticket = serde_json::from_str::<Value>(&tbody)?["ticket"]
        .as_str()
        .ok_or("missing ticket")?
        .to_string();
    let (mut ws, _) = connect_async(format!("ws://{addr}/api/v1/ws")).await?;
    ws.send(WsMsg::Text(
        serde_json::to_string(&WsClientFrame::Authenticate {
            ticket,
            session_epoch: None,
            last_seq: None,
        })?
        .into(),
    ))
    .await?;
    // Read Authenticated first so control_rx is confirmed subscribed before flooding.
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await?;

    // Flood concurrent FullSnapshot-emitting Resets (> control_channel_cap = 2) so the WS
    // consumer deterministically lags on control_rx and is closed with 4001 ResyncRequired.
    let futs = (0..64).map(|_| {
        let h = handle.clone();
        async move { h.lifecycle(None, LifecycleAction::Reset).await }
    });
    let _ = futures_util::future::join_all(futs).await;

    let mut saw_4001 = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), ws.next()).await {
            Ok(Some(Ok(WsMsg::Close(Some(frame))))) => {
                if u16::from(frame.code) == WS_CLOSE_RESYNC_REQUIRED {
                    saw_4001 = true;
                }
                break;
            }
            Ok(Some(Ok(_))) => continue,
            _ => break,
        }
    }
    assert!(
        saw_4001,
        "expected slow control consumer to receive close 4001"
    );
    let prom = state.metrics.render_text().map_err(|e| e.to_string())?;
    assert!(prom.contains("imperium_ws_control_resyncs_total 1"));

    server.abort();
    state.sessions.shutdown_all().await;
    Ok(())
}
