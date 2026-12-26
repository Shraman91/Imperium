//! `imperium-api` server binary hosting the public REST/WS listener and a separate
//! internal Prometheus `/metrics` listener with graceful shutdown.

use imperium_api::{ApiConfig, build_metrics_router, build_router, init_app_state};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("imperium_api=info,tower_http=info")),
        )
        .init();

    let config = ApiConfig::from_env()?;
    let bind_addr = config.bind_addr;
    let metrics_addr = config.metrics_bind_addr;

    let state = init_app_state(config).await?;
    let sweeper = state.sessions.spawn_idle_sweeper();

    let api_app = build_router(state.clone())?;
    let metrics_app = build_metrics_router(state.metrics.clone());

    let api_listener = TcpListener::bind(bind_addr).await?;
    let metrics_listener = TcpListener::bind(metrics_addr).await?;

    tracing::info!(
        api_addr = %bind_addr,
        metrics_addr = %metrics_addr,
        auth_mode = state.auth.mode_label(),
        "IMPERIUM API server listening"
    );

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let mut metrics_rx = shutdown_rx.clone();
    let mut api_rx = shutdown_rx;

    let api_srv = axum::serve(api_listener, api_app).with_graceful_shutdown(async move {
        let _ = api_rx.changed().await;
    });
    let metrics_srv =
        axum::serve(metrics_listener, metrics_app).with_graceful_shutdown(async move {
            let _ = metrics_rx.changed().await;
        });

    tokio::select! {
        res = api_srv => {
            if let Err(err) = res {
                tracing::error!(error = %err, "API listener failed");
            }
        }
        res = metrics_srv => {
            if let Err(err) = res {
                tracing::error!(error = %err, "metrics listener failed");
            }
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("shutdown signal received");
            let _ = shutdown_tx.send(true);
        }
    }

    sweeper.abort();
    state.sessions.shutdown_all().await;
    tracing::info!("all simulation sessions drained cleanly");
    Ok(())
}
