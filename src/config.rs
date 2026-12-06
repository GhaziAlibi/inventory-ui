//! Settings, all from environment variables. Startup fails with a clear message when one is
//! missing or invalid.

use std::time::Duration;

use regex::Regex;

use crate::log::Level;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessConfig {
    /// Development only (`ACCESS_DISABLED=true` with `APP_ENV=development`)
    Disabled,
    /// Cloudflare Access: team domain (e.g. `example.cloudflareaccess.com`) and application AUD tag
    Cloudflare { team_domain: String, audience: String },
}

#[derive(Debug, Clone)]
pub struct Config {
    pub app_env: String,
    /// Shown in the header and on empty environments, e.g. "prod-cluster-1"
    pub cluster_name: String,
    pub port: u16,
    pub log_level: Level,
    /// inventory.md, copied into the image at build time
    pub inventory_path: String,
    /// Build identity, shown in the footer
    pub app_version: String,
    pub app_commit: String,
    pub access: AccessConfig,
    /// Live data is cached this long, so a burst of page views makes one round of API calls
    pub cache_ttl: Duration,
    /// Development only: read the cluster objects from JSON files instead of the Kubernetes API
    pub kube_fixtures: Option<String>,
}

/// Reads the settings through `get`, which returns a variable's value (`std::env::var` in the
/// server, a map in tests).
pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
    let var = |name: &str| get(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let mut problems: Vec<String> = Vec::new();
    let app_env = var("APP_ENV").unwrap_or_else(|| "production".into());

    let port = match var("PORT") {
        None => 8080,
        Some(text) => match text.parse::<u16>() {
            Ok(p) if p >= 1 => p,
            _ => {
                problems.push(format!("PORT must be a port number, got \"{text}\""));
                0
            }
        },
    };

    let log_level = match var("LOG_LEVEL").as_deref().unwrap_or("info") {
        "debug" => Level::Debug,
        "info" => Level::Info,
        "warn" => Level::Warn,
        "error" => Level::Error,
        _ => {
            problems.push("LOG_LEVEL must be one of debug, info, warn, error".into());
            Level::Info
        }
    };

    let cache_ttl = match var("CACHE_TTL_MS") {
        None => Duration::from_millis(10_000),
        Some(text) => text.parse::<u64>().map(Duration::from_millis).unwrap_or_else(|_| {
            problems.push("CACHE_TTL_MS must be a number of milliseconds".into());
            Duration::ZERO
        }),
    };

    let access = if get("ACCESS_DISABLED").as_deref() == Some("true") {
        // Only for a laptop run: in the cluster every request must carry a valid Access token
        if app_env != "development" {
            problems.push("ACCESS_DISABLED=true is only allowed with APP_ENV=development".into());
        }
        AccessConfig::Disabled
    } else {
        let team_domain = var("ACCESS_TEAM_DOMAIN").unwrap_or_default();
        let audience = var("ACCESS_AUD").unwrap_or_default();
        if !Regex::new(r"^[a-z0-9-]+\.cloudflareaccess\.com$").unwrap().is_match(&team_domain) {
            problems.push("ACCESS_TEAM_DOMAIN must be <team>.cloudflareaccess.com".into());
        }
        if !Regex::new(r"^[0-9a-f]{64}$").unwrap().is_match(&audience) {
            problems.push("ACCESS_AUD must be the Access application AUD tag (64 hex characters)".into());
        }
        AccessConfig::Cloudflare { team_domain, audience }
    };

    let kube_fixtures = var("KUBE_FIXTURES");
    if kube_fixtures.is_some() && app_env != "development" {
        problems.push("KUBE_FIXTURES is only allowed with APP_ENV=development".into());
    }

    if !problems.is_empty() {
        return Err(format!("Invalid configuration:\n- {}", problems.join("\n- ")));
    }

    Ok(Config {
        app_env,
        cluster_name: var("CLUSTER_NAME").unwrap_or_else(|| "cluster".into()),
        port,
        log_level,
        inventory_path: var("INVENTORY_PATH").unwrap_or_else(|| "/app/inventory.md".into()),
        app_version: var("APP_VERSION").unwrap_or_else(|| "dev".into()),
        app_commit: var("APP_COMMIT").unwrap_or_else(|| "unknown".into()),
        access,
        cache_ttl,
        kube_fixtures,
    })
}

pub fn from_env() -> Result<Config, String> {
    load(|name| std::env::var(name).ok())
}
