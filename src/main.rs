//! `inventory-ui`: serve the pages. `inventory-ui check [path]`: check an inventory.md.
//! `inventory-ui healthcheck`: the container's health check (the image has no shell or wget).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use inventory_ui::access::{Access, Verifier};
use inventory_ui::config::{self, AccessConfig};
use inventory_ui::kube::{Fixtures, InCluster, Lister, SnapshotCache};
use inventory_ui::log::Logger;
use inventory_ui::server::{self, AppState};
use inventory_ui::{check, inventory, telemetry, time, tls};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("check") => {
            let path = args.get(2).cloned().or_else(|| std::env::var("INVENTORY_PATH").ok()).unwrap_or_else(|| "inventory.md".into());
            std::process::exit(check::run(&path));
        }
        Some("healthcheck") => std::process::exit(healthcheck()),
        Some("--version") => println!("inventory-ui {}", env!("CARGO_PKG_VERSION")),
        Some(other) => {
            eprintln!(
                "unknown command \"{other}\"\nusage: inventory-ui              serve the pages\n       inventory-ui check [path]   check an inventory.md\n       inventory-ui healthcheck    ask the running server for /healthz"
            );
            std::process::exit(2);
        }
        None => std::process::exit(start()),
    }
}

/// Settings, logs and tracing, then the server on the Tokio runtime. The trace exporter uses a
/// blocking HTTP client on its own thread: it is built and shut down outside the runtime.
fn start() -> i32 {
    tls::install_crypto();
    let config = match config::from_env() {
        Ok(c) => c,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let log = Logger::new(config.log_level, "inventory-ui", &config.app_env, &config.app_version);
    {
        // A panic ends only the request that hit it; it is logged as one line like the rest
        let log = log.clone();
        std::panic::set_hook(Box::new(move |info| log.error("panic", json!({ "error": info.to_string() }))));
    }
    let tracer = match telemetry::init(&config.app_version) {
        Ok(t) => t,
        Err(e) => {
            log.error("tracing disabled", json!({ "error": e }));
            None
        }
    };

    let code = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(serve(&config, &log)),
        Err(e) => {
            log.error("cannot start the runtime", json!({ "error": e.to_string() }));
            1
        }
    };
    if let Some(provider) = tracer {
        // Sends the spans still buffered
        let _ = provider.shutdown();
    }
    code
}

async fn serve(config: &config::Config, log: &Logger) -> i32 {
    let source = match std::fs::read_to_string(&config.inventory_path) {
        Ok(s) => s,
        Err(e) => {
            log.error("cannot read the inventory", json!({ "path": config.inventory_path, "error": e.to_string() }));
            return 1;
        }
    };
    let inventory = inventory::parse(&source);

    let lister: Arc<dyn Lister> = match &config.kube_fixtures {
        Some(dir) => Arc::new(Fixtures { dir: dir.into() }),
        None => match InCluster::from_env() {
            Ok(l) => Arc::new(l),
            Err(e) => {
                log.error("cannot reach the Kubernetes API", json!({ "error": e }));
                return 1;
            }
        },
    };

    let access = match &config.access {
        AccessConfig::Disabled => Access::Disabled,
        AccessConfig::Cloudflare { team_domain, audience } => {
            let client = match reqwest::Client::builder().tls_backend_preconfigured(tls::public_roots()).timeout(Duration::from_secs(5)).build() {
                Ok(c) => c,
                Err(e) => {
                    log.error("cannot build the Access client", json!({ "error": e.to_string() }));
                    return 1;
                }
            };
            Access::Cloudflare(Box::new(Verifier::remote(team_domain, audience, client)))
        }
    };

    let apps: Vec<&str> = inventory.sections.iter().filter_map(|s| s.app_id.as_deref()).collect();
    let fields = json!({
        "port": config.port,
        "sections": inventory.sections.len(),
        "apps": apps,
        "live": if config.kube_fixtures.is_some() { "fixtures" } else { "kubernetes" },
        "access": if config.access == AccessConfig::Disabled { "disabled" } else { "cloudflare" },
    });

    let clock = time::system_clock();
    let cache = SnapshotCache::new(lister, config.cache_ttl, clock.clone());
    let state = Arc::new(AppState::new(
        inventory,
        cache,
        access,
        log.clone(),
        config.app_version.clone(),
        config.app_commit.clone(),
        config.cluster_name.clone(),
        clock,
    ));

    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", config.port)).await {
        Ok(l) => l,
        Err(e) => {
            log.error("cannot listen", json!({ "port": config.port, "error": e.to_string() }));
            return 1;
        }
    };
    log.info("listening", fields);

    let stopping = state.clone();
    let shutdown_log = log.clone();
    let shutdown = async move {
        stop_signal().await;
        // Kubernetes sends SIGTERM after the preStop sleep: finish open requests, then exit
        stopping.shutting_down.store(true, Ordering::Relaxed);
        shutdown_log.info("shutting down", json!({}));
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            std::process::exit(0);
        });
    };
    let served = axum::serve(listener, server::router(state)).with_graceful_shutdown(shutdown).await;
    match served {
        Ok(()) => 0,
        Err(e) => {
            log.error("server stopped", json!({ "error": e.to_string() }));
            1
        }
    }
}

async fn stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM can be handled");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT can be handled");
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

/// GET /healthz on the local server: exit 0 on HTTP 200
fn healthcheck() -> i32 {
    use std::io::{Read, Write};
    let port = std::env::var("PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(8080);
    let timeout = Some(Duration::from_secs(3));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3)) else { return 1 };
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    if stream.write_all(b"GET /healthz HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").is_err() {
        return 1;
    }
    let mut head = [0u8; 12];
    match stream.read_exact(&mut head) {
        Ok(()) if head.starts_with(b"HTTP/1.") && &head[8..12] == b" 200" => 0,
        _ => 1,
    }
}
