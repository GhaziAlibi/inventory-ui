use std::collections::HashMap;
use std::time::Duration;

use inventory_ui::config::{AccessConfig, Config, load};

fn with(vars: &[(&str, &str)]) -> Result<Config, String> {
    let map: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    load(|name| map.get(name).cloned())
}

const ACCESS: [(&str, &str); 2] =
    [("ACCESS_TEAM_DOMAIN", "example.cloudflareaccess.com"), ("ACCESS_AUD", "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")];

fn plus(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    ACCESS.iter().chain(extra).copied().collect()
}

#[test]
fn reads_a_production_configuration() {
    let c = with(&plus(&[("PORT", "8080"), ("APP_VERSION", "1.0.0"), ("APP_COMMIT", "abc")])).unwrap();
    assert_eq!(c.app_env, "production");
    assert_eq!(c.access, AccessConfig::Cloudflare { team_domain: "example.cloudflareaccess.com".into(), audience: "f".repeat(64) });
    assert_eq!(c.inventory_path, "/app/inventory.md");
    assert_eq!(c.cluster_name, "cluster");
    assert_eq!(c.cache_ttl, Duration::from_secs(10));
    assert_eq!(c.port, 8080);
}

#[test]
fn refuses_to_run_without_access_outside_development() {
    assert!(with(&[("ACCESS_DISABLED", "true")]).unwrap_err().contains("only allowed with APP_ENV=development"));
    assert!(with(&plus(&[("KUBE_FIXTURES", "/x")])).unwrap_err().contains("KUBE_FIXTURES is only allowed"));
    let none = with(&[]).unwrap_err();
    assert!(none.contains("ACCESS_TEAM_DOMAIN") && none.contains("ACCESS_AUD"), "{none}");
    assert!(with(&[ACCESS[0], ("ACCESS_AUD", "short")]).unwrap_err().contains("ACCESS_AUD"));
    assert_eq!(with(&[("APP_ENV", "development"), ("ACCESS_DISABLED", "true")]).unwrap().access, AccessConfig::Disabled);
}

#[test]
fn refuses_a_bad_port_or_log_level() {
    assert!(with(&plus(&[("PORT", "99999")])).unwrap_err().contains("PORT"));
    assert!(with(&plus(&[("PORT", "0")])).unwrap_err().contains("PORT"));
    assert!(with(&plus(&[("LOG_LEVEL", "loud")])).unwrap_err().contains("LOG_LEVEL"));
    assert!(with(&plus(&[("CACHE_TTL_MS", "-1")])).unwrap_err().contains("CACHE_TTL_MS"));
}
