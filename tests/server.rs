mod common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use http_body_util::BodyExt as _;
use inventory_ui::access::{Access, Verifier};
use inventory_ui::kube::{Fixtures, SnapshotCache};
use inventory_ui::log::{Level, Logger};
use inventory_ui::server::{AppState, router};
use jsonwebtoken::jwk::JwkSet;
use regex::Regex;
use serde_json::{Value, json};
use tower::ServiceExt as _;

const TEAM: &str = "example-team.cloudflareaccess.com";

fn aud() -> String {
    "a".repeat(64)
}

fn key() -> &'static RsaKeyPair {
    static KEY: OnceLock<RsaKeyPair> = OnceLock::new();
    KEY.get_or_init(|| RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap())
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// An Access token signed with the test key; `claims` overrides the defaults
fn sign(claims: Value) -> String {
    let mut body = json!({ "iss": format!("https://{TEAM}"), "aud": [aud()], "iat": unix_now(), "exp": unix_now() + 600, "email": "a@b.c" });
    for (k, v) in claims.as_object().unwrap() {
        body[k] = v.clone();
    }
    let message = format!("{}.{}", B64.encode(json!({ "alg": "RS256", "kid": "k1", "typ": "JWT" }).to_string()), B64.encode(body.to_string()));
    let mut signature = vec![0; key().public_modulus_len()];
    key().sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), message.as_bytes(), &mut signature).unwrap();
    format!("{message}.{}", B64.encode(signature))
}

fn jwks() -> JwkSet {
    let public = key().public_key();
    serde_json::from_value(json!({ "keys": [{
        "kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig",
        "n": B64.encode(public.modulus().big_endian_without_leading_zero()),
        "e": B64.encode(public.exponent().big_endian_without_leading_zero()),
    }] }))
    .unwrap()
}

struct App {
    router: Router,
    logs: Arc<Mutex<Vec<Value>>>,
}

fn app() -> App {
    let logs: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = logs.clone();
    let log = Logger::with_sink(Level::Info, "inventory-ui", "test", "test", move |line| sink.lock().unwrap().push(serde_json::from_str(line).unwrap()));
    let clock: inventory_ui::time::Clock = Arc::new(common::now);
    let cache = SnapshotCache::new(Arc::new(Fixtures { dir: common::fixtures() }), Duration::from_secs(60), clock.clone());
    let access = Access::Cloudflare(Box::new(Verifier::with_keys(TEAM, &aud(), jwks())));
    let state = AppState::new(common::load_inventory(), cache, access, log, "1.2.3".into(), "abcdef1234567890".into(), "demo-1".into(), clock);
    App { router: router(Arc::new(state)), logs }
}

async fn send(app: &App, method: &str, path: &str, token: Option<&str>, headers: &[(&str, &str)]) -> Response<Body> {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header("cf-access-jwt-assertion", t);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    app.router.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap()
}

async fn body(res: Response<Body>) -> String {
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

async fn get(app: &App, path: &str) -> String {
    let res = send(app, "GET", path, Some(&sign(json!({}))), &[]).await;
    assert_eq!(res.status(), StatusCode::OK, "{path}");
    body(res).await
}

#[tokio::test]
async fn health_endpoints_answer_without_a_token() {
    let app = app();
    assert_eq!(send(&app, "GET", "/healthz", None, &[]).await.status(), StatusCode::OK);
    assert_eq!(body(send(&app, "GET", "/readyz", None, &[]).await).await, "ready\n");
    assert!(app.logs.lock().unwrap().is_empty(), "health checks are not logged");
}

#[tokio::test]
async fn refuses_every_page_without_a_valid_access_token() {
    let app = app();
    let past = unix_now() - 3600;
    for (path, token) in [
        ("/", None),
        ("/static/style.css", None),
        ("/", Some(sign(json!({ "aud": ["b".repeat(64)] })))),
        ("/", Some(sign(json!({ "iss": "https://other.cloudflareaccess.com" })))),
        ("/", Some(sign(json!({ "exp": past })))),
        ("/", Some(sign(json!({ "nbf": unix_now() + 3600 })))),
        ("/", Some("not-a-jwt".to_owned())),
        // Signed by the right key, then changed
        (
            "/",
            Some({
                let t = sign(json!({}));
                let mut parts: Vec<&str> = t.split('.').collect();
                let forged =
                    B64.encode(json!({ "iss": format!("https://{TEAM}"), "aud": [aud()], "exp": unix_now() + 600, "email": "boss@example.com" }).to_string());
                parts[1] = &forged;
                parts.join(".")
            }),
        ),
    ] {
        assert_eq!(send(&app, "GET", path, token.as_deref(), &[]).await.status(), StatusCode::FORBIDDEN, "{path} {token:?}");
    }
    let logs = app.logs.lock().unwrap();
    assert_eq!(logs.iter().filter(|l| l["message"] == "access denied").count(), 8);
    // The token is never logged
    assert!(!serde_json::to_string(&*logs).unwrap().contains("not-a-jwt"));
}

#[tokio::test]
async fn refuses_a_token_signed_with_another_algorithm() {
    let app = app();
    let header = B64.encode(json!({ "alg": "HS256", "kid": "k1" }).to_string());
    let claims = B64.encode(json!({ "iss": format!("https://{TEAM}"), "aud": [aud()], "exp": unix_now() + 600 }).to_string());
    let token = format!("{header}.{claims}.{}", B64.encode("x"));
    assert_eq!(send(&app, "GET", "/", Some(&token), &[]).await.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn serves_every_page_with_a_valid_token_showing_who_is_signed_in() {
    let app = app();
    let token = sign(json!({ "email": "owner@example.com" }));
    for (path, status) in [
        ("/", 200),
        ("/apps/shop", 200),
        ("/apps/blog", 200),
        ("/apps/market", 200),
        ("/apps/keeper", 200),
        ("/apps/inventory", 200),
        ("/platform", 200),
        ("/docs", 200),
        ("/docs/servers", 200),
        ("/docs/open-items", 200),
        ("/apps/nope", 404),
        ("/docs/nope", 404),
        ("/apps/Shop", 404),
        ("/../etc/passwd", 404),
    ] {
        let res = send(&app, "GET", path, Some(&token), &[]).await;
        assert_eq!(res.status().as_u16(), status, "{path}");
        let text = body(res).await;
        assert!(text.contains("owner@example.com"), "{path}");
        assert!(text.trim_end().ends_with("</html>"), "{path}");
    }
}

#[tokio::test]
async fn sends_strict_security_headers_and_never_caches_pages() {
    let app = app();
    let res = send(&app, "GET", "/", Some(&sign(json!({}))), &[]).await;
    let h = res.headers();
    assert_eq!(
        h["content-security-policy"],
        "default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["cache-control"], "no-store");
    let text = body(res).await;
    assert!(!Regex::new(r"(?i)<script|\sstyle=|\son[a-z]+=").unwrap().is_match(&text));
}

#[tokio::test]
async fn the_home_page_shows_every_application_and_the_live_state() {
    let app = app();
    let text = get(&app, "/").await;
    for name in ["Shop", "Blog", "Market", "Keeper", "Platform"] {
        assert!(text.contains(&format!(">{name}</a></h3>")), "{name}");
    }
    assert!(text.contains("Everything checks out."));
    assert!(text.contains("<span class=\"brand-host\">demo-1</span>"));
    assert!(text.contains("staging.shop.example.com"));
    assert!(text.contains("<meta http-equiv=\"refresh\" content=\"60\">"));
    assert!(text.contains("2 open items"));
    assert!(text.contains("<code>abcdef123456</code>"));
}

#[tokio::test]
async fn the_menu_stays_the_same_size_whatever_the_number_of_applications() {
    let app = app();
    let text = get(&app, "/apps/keeper").await;
    let nav = Regex::new(r#"<nav class="nav"[^>]*>([\s\S]*?)</nav>"#).unwrap().captures(&text).unwrap()[1].to_owned();
    let hrefs: Vec<String> = Regex::new(r#"href="([^"]+)""#).unwrap().captures_iter(&nav).map(|m| m[1].to_owned()).collect();
    assert_eq!(hrefs, ["/", "/platform", "/docs"]);
    assert!(nav.contains("<a href=\"/\" aria-current=\"page\">"));
}

#[tokio::test]
async fn an_application_page_shows_both_environments_and_its_inventory_section() {
    let app = app();
    let text = get(&app, "/apps/keeper").await;
    assert!(text.contains("<code>keeper-staging</code>"));
    assert!(text.contains("No <code>keeper-production</code> namespace on demo-1"));
    assert!(text.contains("api-staging.keeper.example.com"));
    assert!(text.contains("keys-backup"));
    assert!(text.contains("not run yet"));
    assert!(text.contains("Details from <code>inventory.md</code>"));
}

#[tokio::test]
async fn serves_static_files_with_a_validator_and_their_content_type() {
    let app = app();
    let token = sign(json!({}));
    let css = send(&app, "GET", "/static/style.css", Some(&token), &[]).await;
    assert_eq!(css.status(), StatusCode::OK);
    assert_eq!(css.headers()["content-type"], "text/css; charset=utf-8");
    assert_eq!(css.headers()["cache-control"], "private, max-age=86400");
    let etag = css.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(send(&app, "GET", "/static/style.css", Some(&token), &[("if-none-match", &etag)]).await.status(), StatusCode::NOT_MODIFIED);
    // The page links the stylesheet with its content hash
    let home = get(&app, "/").await;
    assert!(home.contains(&format!("/static/style.css?v={}", &etag.trim_matches('"')[..10])));
    let font = send(&app, "GET", "/static/fonts/ibm-plex-mono-latin-400-normal.woff2", Some(&token), &[]).await;
    assert_eq!(font.headers()["content-type"], "font/woff2");
    assert_eq!(send(&app, "GET", "/static/fonts/other.woff2", Some(&token), &[]).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(send(&app, "GET", "/static/fonts/LICENSE-ibm-plex-mono.txt", Some(&token), &[]).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn redirects_an_application_section_to_its_application_page() {
    let app = app();
    let res = send(&app, "GET", "/docs/shop", Some(&sign(json!({}))), &[]).await;
    assert_eq!(res.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(res.headers()["location"], "/apps/shop");
}

#[tokio::test]
async fn answers_head_and_refuses_other_methods() {
    let app = app();
    let token = sign(json!({}));
    let head = send(&app, "HEAD", "/", Some(&token), &[]).await;
    assert_eq!(head.status(), StatusCode::OK);
    let length: usize = head.headers()["content-length"].to_str().unwrap().parse().unwrap();
    assert!(length > 1000);
    assert_eq!(body(head).await, "");
    let post = send(&app, "POST", "/", Some(&token), &[]).await;
    assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(post.headers()["allow"], "GET, HEAD");
}

#[tokio::test]
async fn logs_requests_as_json() {
    let app = app();
    get(&app, "/").await;
    send(&app, "GET", "/nope", Some(&sign(json!({}))), &[]).await;
    let logs = app.logs.lock().unwrap();
    let lines: Vec<&Value> = logs.iter().filter(|l| l["message"] == "request").collect();
    assert_eq!(lines.len(), 2);
    for l in &lines {
        assert!(l["status"].is_u64() && l["duration_ms"].is_f64() && l["method"] == "GET", "{l}");
        assert_eq!(l["service"], "inventory-ui");
        assert!(l["timestamp"].as_str().unwrap().ends_with('Z'));
    }
    assert_eq!(lines[1]["status"], 404);
}
