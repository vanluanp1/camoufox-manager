use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use camoufox_manager::api;
use camoufox_manager::backup;
use camoufox_manager::config::{AppPaths, AppState, LogRingBuffer};
use camoufox_manager::core_manager;
use camoufox_manager::gui;
use camoufox_manager::mcp;
use camoufox_manager::models::{now_rfc3339, LogEntry};
use camoufox_manager::service;

/// Dual-Engine Antidetect Profile Manager (Camoucat Firefox + fingerprint-chromium).
#[derive(Debug, Parser)]
#[command(name = "camoufox-manager", version, about)]
struct Cli {
    /// Run in MCP Stdio JSON-RPC 2.0 server mode (stdout reserved strictly for MCP protocol)
    #[arg(long)]
    mcp: bool,

    /// Run ONLY the local HTTP REST API, Web Dashboard & Streamable HTTP MCP server (no desktop GUI)
    #[arg(long, alias = "server-only")]
    headless: bool,

    /// Port to bind the local Web Dashboard & REST API on 127.0.0.1
    #[arg(long, short)]
    port: Option<u16>,

    /// Custom portable data directory (defaults to ./data or $CAMOUFOX_DATA_DIR)
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Disable automatic browser core update checks on startup
    #[arg(long)]
    no_auto_update: bool,

    /// Initial GUI tab to open (profiles, proxies, sync, cores, backup, settings)
    #[arg(long, hide = true)]
    tab: Option<String>,
}

/// Custom tracing layer forwarding formatted events into the redacted in-memory diagnostics buffer.
struct RingBufferLayer {
    buffer: Arc<LogRingBuffer>,
}

struct MessageVisitor {
    message: String,
    extras: Vec<String>,
}

impl MessageVisitor {
    fn new() -> Self {
        Self {
            message: String::new(),
            extras: Vec::new(),
        }
    }

    fn finish(self) -> String {
        if self.extras.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.extras.join(" ")
        } else {
            format!("{} {}", self.message, self.extras.join(" "))
        }
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.extras.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.extras.push(format!("{}={:?}", field.name(), value));
        }
    }
}

impl<S: Subscriber> Layer<S> for RingBufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor::new();
        event.record(&mut visitor);

        self.buffer.push(LogEntry {
            timestamp: now_rfc3339(),
            level: meta.level().to_string(),
            target: meta.target().to_string(),
            message: visitor.finish(),
        });
    }
}

fn init_tracing(paths: &AppPaths, ring_buffer: Arc<LogRingBuffer>) -> WorkerGuard {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("camoufox_manager=info,tower_http=info,warn"));

    let file_appender = tracing_appender::rolling::daily(&paths.logs_dir, "app.jsonl");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);

    // STRICT INVARIANT: Never log to stdout so `--mcp` JSON-RPC stdio remains uncorrupted.
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(true)
        .compact();

    let json_file_layer = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(file_writer)
        .with_current_span(false);

    let ring_layer = RingBufferLayer {
        buffer: ring_buffer,
    };

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(json_file_layer)
        .with(ring_layer)
        .try_init();

    guard
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "failed to install Ctrl+C handler");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                let _ = sig.recv().await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {
            tracing::info!("received Ctrl+C shutdown signal");
        }
        () = terminate => {
            tracing::info!("received SIGTERM shutdown signal");
        }
    }
}

/// Bind the loopback Local API server on `preferred_port`.
/// When `allow_fallback` is `true` (default Desktop GUI launch without an explicit `--port`),
/// `AddrInUse` automatically falls back through `(preferred_port + 1)..=(preferred_port + 20)`
/// and then `127.0.0.1:0` so the GUI window always opens even if another instance occupies the default port.
async fn bind_local_listener(
    preferred_port: u16,
    allow_fallback: bool,
) -> anyhow::Result<(TcpListener, u16, Option<String>)> {
    let primary_addr = SocketAddr::from(([127, 0, 0, 1], preferred_port));
    match TcpListener::bind(primary_addr).await {
        Ok(listener) => {
            let actual_port = listener
                .local_addr()
                .context("failed to read bound loopback address")?
                .port();
            Ok((listener, actual_port, None))
        }
        Err(err) if allow_fallback && err.kind() == std::io::ErrorKind::AddrInUse => {
            for offset in 1..=20u16 {
                if let Some(candidate) = preferred_port.checked_add(offset) {
                    if candidate == 0 {
                        continue;
                    }
                    let addr = SocketAddr::from(([127, 0, 0, 1], candidate));
                    if let Ok(listener) = TcpListener::bind(addr).await {
                        let actual_port = listener
                            .local_addr()
                            .context("failed to read bound fallback loopback address")?
                            .port();
                        tracing::warn!(
                            preferred_port,
                            actual_port,
                            "preferred loopback port is already in use; fell back to free port"
                        );
                        let warning = format!(
                            "Cổng {preferred_port} đang bận — Local API tự động dùng cổng {actual_port}"
                        );
                        return Ok((listener, actual_port, Some(warning)));
                    }
                }
            }

            let ephemeral_addr = SocketAddr::from(([127, 0, 0, 1], 0));
            let listener = TcpListener::bind(ephemeral_addr).await.with_context(|| {
                format!(
                    "failed to bind fallback ephemeral local server after port {preferred_port} was busy"
                )
            })?;
            let actual_port = listener
                .local_addr()
                .context("failed to read bound ephemeral loopback address")?
                .port();
            tracing::warn!(
                preferred_port,
                actual_port,
                "preferred loopback port range is busy; fell back to ephemeral port"
            );
            let warning = format!(
                "Cổng {preferred_port} đang bận — Local API tự động dùng cổng {actual_port}"
            );
            Ok((listener, actual_port, Some(warning)))
        }
        Err(err) => Err(err)
            .with_context(|| format!("failed to bind local server on http://{primary_addr}")),
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio multi-threaded runtime")?;

    let paths = match cli.data_dir {
        Some(custom_data) => {
            let root = custom_data
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| custom_data.clone());
            AppPaths::from_data_dir(root, custom_data)
        }
        None => AppPaths::detect().context("failed to determine portable application paths")?,
    };

    let state = Arc::new(AppState::init(paths).context("failed to initialize application state")?);
    let _log_guard = init_tracing(&state.paths, Arc::clone(&state.log_buffer));

    match core_manager::discover_installed_cores(&state) {
        Ok(count) => {
            tracing::info!(
                discovered = count,
                data_dir = %state.paths.data_dir.display(),
                "initialized browser core inventory"
            );
        }
        Err(err) => {
            tracing::warn!(error = %err, "initial browser core discovery encountered an error");
        }
    }

    // Mode 1: Pure Stdio MCP server (zero stdout logs, no GUI window)
    if cli.mcp {
        return rt.block_on(async {
            let run_result = mcp::run_stdio(Arc::clone(&state)).await;
            service::shutdown_all(&state).await;
            run_result.context("MCP stdio server terminated with error")?;
            Ok(())
        });
    }

    let settings = state
        .db
        .get_app_settings()
        .context("failed to load application settings")?;
    let preferred_port = cli.port.unwrap_or(settings.bind_port);

    let _backup_scheduler = {
        let _enter = rt.enter();
        backup::spawn_auto_backup_scheduler(Arc::clone(&state))
    };

    if !cli.no_auto_update && settings.auto_update_cores {
        let update_state = Arc::clone(&state);
        rt.spawn(async move {
            match core_manager::check_remote_releases(&update_state).await {
                Ok(status) => {
                    tracing::info!(
                        camoucat_update = status.camoucat.update_available,
                        chromium_update = status.chromium.update_available,
                        "startup remote core update check complete"
                    );
                }
                Err(err) => {
                    tracing::warn!(error = %err, "startup remote core update check failed");
                }
            }
        });
    }

    let allow_port_fallback = !cli.headless && cli.port.is_none();
    let (listener, port, startup_warning) =
        rt.block_on(bind_local_listener(preferred_port, allow_port_fallback))?;

    tracing::info!(
        url = %format!("http://127.0.0.1:{port}"),
        auth_token_file = %state.paths.auth_token_path.display(),
        headless = cli.headless,
        "Camoufox Manager server listening on loopback"
    );

    let app = api::build_router(Arc::clone(&state));

    // Mode 2: Headless / Server-only mode (HTTP API + Web UI + HTTP MCP, no desktop window)
    if cli.headless {
        return rt.block_on(async {
            axum::serve(listener, app)
                .with_graceful_shutdown(shutdown_signal())
                .await
                .context("HTTP server exited with error")?;

            tracing::info!("shutting down running browser profiles, relays, and synchronizer");
            service::shutdown_all(&state).await;
            Ok(())
        });
    }

    // Mode 3 (Default): Native Desktop GUI on main OS thread + Axum Local API in background Tokio task
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let server_handle = rt.spawn(async move {
        let serve_res = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.wait_for(|&stopped| stopped).await;
            })
            .await;
        if let Err(err) = serve_res {
            tracing::error!(error = %err, "background HTTP server exited with error");
        }
    });

    let initial_tab = cli.tab.as_deref().and_then(gui::NavView::from_cli_arg);

    let gui_result = gui::launch_desktop_gui_with_options(
        Arc::clone(&state),
        rt.handle().clone(),
        port,
        startup_warning,
        initial_tab,
    );

    tracing::info!("desktop GUI closed; shutting down background server, browsers, and relays");
    let _ = shutdown_tx.send(true);
    rt.block_on(async {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), server_handle).await;
        service::shutdown_all(&state).await;
    });

    gui_result.context("desktop GUI exited with error")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bind_local_listener_falls_back_when_allowed_and_errors_when_strict() {
        let occupant = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind occupant");
        let busy_port = occupant.local_addr().expect("local addr").port();

        // Strict mode (--headless or explicit --port) must return an error on AddrInUse.
        let strict = bind_local_listener(busy_port, false).await;
        assert!(strict.is_err());

        // Default Desktop GUI mode must automatically bind a free fallback port with a warning.
        let (fallback_listener, actual_port, warning) = bind_local_listener(busy_port, true)
            .await
            .expect("fallback bind");
        assert_ne!(actual_port, busy_port);
        assert_eq!(
            fallback_listener
                .local_addr()
                .expect("fallback addr")
                .port(),
            actual_port
        );
        let warn_msg = warning.expect("expected startup warning");
        assert!(warn_msg.contains(&busy_port.to_string()));
        assert!(warn_msg.contains(&actual_port.to_string()));
    }
}
