//! Dedicated Prometheus runtime metrics (strictly separated from simulated network metrics).
//!
//! Only real backend application metrics live here with strictly bounded low-cardinality labels.
//! Simulated network metrics (`PDR`, simulated latency, drops, queues, retransmits) are served
//! exclusively on session-scoped REST/WS endpoints.

use prometheus::{
    Encoder, Histogram, HistogramOpts, HistogramVec, IntCounter, IntCounterVec, IntGauge, Opts,
    Registry, TextEncoder,
};

/// Real backend runtime Prometheus metrics backed by an isolated [`Registry`].
#[derive(Clone)]
pub struct RuntimeMetrics {
    registry: Registry,
    /// HTTP request count labeled by `(method, route_pattern, status_class)`.
    pub http_requests_total: IntCounterVec,
    /// HTTP request latency labeled by `(method, route_pattern)`.
    pub http_request_duration_seconds: HistogramVec,
    /// Active authenticated WebSocket connections.
    pub ws_connections_active: IntGauge,
    /// Outbound WebSocket frames sent labeled by `lane` (`control|visual|telemetry`).
    pub ws_messages_sent_total: IntCounterVec,
    /// Dropped/conflated visual-lane packet batches due to slow consumers.
    pub ws_visual_drops_total: IntCounter,
    /// Control-lane slow-consumer disconnects requiring resync (`4001`).
    pub ws_control_resyncs_total: IntCounter,
    /// Active simulation session actors currently alive in memory.
    pub sim_sessions_active: IntGauge,
    /// Real wall-clock duration spent executing simulation tick batches.
    pub sim_tick_duration_seconds: Histogram,
    /// Rejected simulation/API commands labeled by bounded `reason`.
    pub sim_commands_rejected_total: IntCounterVec,
}

impl RuntimeMetrics {
    /// Construct a fresh isolated Prometheus metrics registry.
    pub fn new() -> Result<Self, prometheus::Error> {
        let registry = Registry::new();

        let http_requests_total = IntCounterVec::new(
            Opts::new(
                "imperium_http_requests_total",
                "Total HTTP requests served by imperium-api",
            ),
            &["method", "route", "status"],
        )?;
        let http_request_duration_seconds = HistogramVec::new(
            HistogramOpts::new(
                "imperium_http_request_duration_seconds",
                "HTTP request handling wall-clock latency in seconds",
            )
            .buckets(vec![
                0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0,
            ]),
            &["method", "route"],
        )?;
        let ws_connections_active = IntGauge::new(
            "imperium_ws_connections_active",
            "Active authenticated WebSocket connections",
        )?;
        let ws_messages_sent_total = IntCounterVec::new(
            Opts::new(
                "imperium_ws_messages_sent_total",
                "WebSocket frames sent grouped by lane",
            ),
            &["lane"],
        )?;
        let ws_visual_drops_total = IntCounter::new(
            "imperium_ws_visual_drops_total",
            "Lossy visual-lane packet batches skipped due to slow consumers",
        )?;
        let ws_control_resyncs_total = IntCounter::new(
            "imperium_ws_control_resyncs_total",
            "WebSocket connections closed with 4001 ResyncRequired after control lag",
        )?;
        let sim_sessions_active = IntGauge::new(
            "imperium_sim_sessions_active",
            "Currently active isolated simulation session actors",
        )?;
        let sim_tick_duration_seconds = Histogram::with_opts(
            HistogramOpts::new(
                "imperium_sim_tick_duration_seconds",
                "Real wall-clock duration of simulation tick batches in seconds",
            )
            .buckets(vec![
                0.0001, 0.0005, 0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25,
            ]),
        )?;
        let sim_commands_rejected_total = IntCounterVec::new(
            Opts::new(
                "imperium_sim_commands_rejected_total",
                "Rejected session/API commands grouped by bounded reason",
            ),
            &["reason"],
        )?;

        registry.register(Box::new(http_requests_total.clone()))?;
        registry.register(Box::new(http_request_duration_seconds.clone()))?;
        registry.register(Box::new(ws_connections_active.clone()))?;
        registry.register(Box::new(ws_messages_sent_total.clone()))?;
        registry.register(Box::new(ws_visual_drops_total.clone()))?;
        registry.register(Box::new(ws_control_resyncs_total.clone()))?;
        registry.register(Box::new(sim_sessions_active.clone()))?;
        registry.register(Box::new(sim_tick_duration_seconds.clone()))?;
        registry.register(Box::new(sim_commands_rejected_total.clone()))?;

        Ok(Self {
            registry,
            http_requests_total,
            http_request_duration_seconds,
            ws_connections_active,
            ws_messages_sent_total,
            ws_visual_drops_total,
            ws_control_resyncs_total,
            sim_sessions_active,
            sim_tick_duration_seconds,
            sim_commands_rejected_total,
        })
    }

    /// Encode Prometheus text exposition format.
    pub fn render_text(&self) -> Result<String, String> {
        let encoder = TextEncoder::new();
        let families = self.registry.gather();
        let mut buf = Vec::new();
        encoder
            .encode(&families, &mut buf)
            .map_err(|e| e.to_string())?;
        String::from_utf8(buf).map_err(|e| e.to_string())
    }

    /// Increment rejected-command metric with a strictly bounded label.
    pub fn inc_rejected(&self, reason: &'static str) {
        self.sim_commands_rejected_total
            .with_label_values(&[reason])
            .inc();
    }
}
