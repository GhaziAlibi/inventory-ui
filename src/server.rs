//! HTTP server: GET and HEAD only, a fixed set of routes, strict security headers, no client-side
//! scripts. Pages are never cached (they hold live state and private details).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode, header};
use base64::Engine as _;
use opentelemetry::KeyValue;
use opentelemetry::context::FutureExt as _;
use opentelemetry::propagation::Extractor;
use opentelemetry::trace::{SpanKind, Status, TraceContextExt, Tracer};
use serde_json::json;

use crate::access::{Access, AccessResult};
use crate::inventory::Inventory;
use crate::kube::SnapshotCache;
use crate::log::Logger;
use crate::model;
use crate::render::{self, PageContext};
use crate::time::Clock;

const SECURITY_HEADERS: [(&str, &str); 8] = [
    (
        "content-security-policy",
        "default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
    ("permissions-policy", "camera=(), microphone=(), geolocation=(), interest-cohort=()"),
    ("strict-transport-security", "max-age=31536000"),
];

/// Health checks: never traced or logged
const QUIET: [&str; 2] = ["/healthz", "/readyz"];

const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct StaticFile {
    pub body: &'static [u8],
    pub content_type: &'static str,
    pub etag: String,
}

impl StaticFile {
    pub fn new(body: &'static [u8], content_type: &'static str) -> Self {
        let hash = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, body));
        StaticFile { body, content_type, etag: format!("\"{}\"", &hash[..22]) }
    }
}

macro_rules! asset {
    ($path:literal, $type:literal) => {
        (concat!("/static/", $path), StaticFile::new(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/static/", $path)), $type))
    };
}

/// Everything under /static/, built into the binary. Latin font subsets only: every page is English.
pub fn static_files() -> HashMap<&'static str, StaticFile> {
    HashMap::from([
        asset!("style.css", "text/css; charset=utf-8"),
        asset!("favicon.svg", "image/svg+xml"),
        asset!("fonts/ibm-plex-mono-latin-400-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-mono-latin-500-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-mono-latin-600-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-sans-condensed-latin-400-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-sans-condensed-latin-500-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-sans-condensed-latin-600-normal.woff2", "font/woff2"),
        asset!("fonts/ibm-plex-sans-condensed-latin-700-normal.woff2", "font/woff2"),
    ])
}

pub struct AppState {
    pub inventory: Inventory,
    pub cache: SnapshotCache,
    pub access: Access,
    pub log: Logger,
    pub version: String,
    pub commit: String,
    pub cluster_name: String,
    pub now: Clock,
    pub statics: HashMap<&'static str, StaticFile>,
    pub style_version: String,
    pub shutting_down: AtomicBool,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        inventory: Inventory,
        cache: SnapshotCache,
        access: Access,
        log: Logger,
        version: String,
        commit: String,
        cluster_name: String,
        now: Clock,
    ) -> Self {
        let statics = static_files();
        let style_version = statics["/static/style.css"].etag.trim_matches('"').chars().take(10).collect();
        AppState { inventory, cache, access, log, version, commit, cluster_name, now, statics, style_version, shutting_down: AtomicBool::new(false) }
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new().fallback(entry).with_state(state)
}

fn response(status: StatusCode, content_type: Option<&str>, body: Vec<u8>, head: bool, extra: &[(HeaderName, String)]) -> Response<Body> {
    let mut res = Response::builder().status(status);
    let headers = res.headers_mut().expect("a new response builder has headers");
    for (name, value) in SECURITY_HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if let Some(t) = content_type {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(t).expect("content types are ASCII"));
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
    }
    for (name, value) in extra {
        if let Ok(v) = HeaderValue::from_str(value) {
            headers.insert(name.clone(), v);
        }
    }
    res.body(if head { Body::empty() } else { Body::from(body) }).expect("headers are valid")
}

fn text(status: StatusCode, body: &str, head: bool, extra: &[(HeaderName, String)]) -> Response<Body> {
    response(status, Some("text/plain; charset=utf-8"), body.as_bytes().to_vec(), head, extra)
}

fn page(status: StatusCode, body: String, head: bool) -> Response<Body> {
    response(status, Some("text/html; charset=utf-8"), body.into_bytes(), head, &[(header::CACHE_CONTROL, "no-store".into())])
}

fn no_store() -> [(HeaderName, String); 1] {
    [(header::CACHE_CONTROL, "no-store".into())]
}

/// The route, for span names: ids replaced, so traces group by page kind
fn route_of(path: &str) -> &'static str {
    match path {
        "/" => "/",
        "/platform" => "/platform",
        "/docs" => "/docs",
        p if p.starts_with("/apps/") => "/apps/{id}",
        p if p.starts_with("/docs/") => "/docs/{slug}",
        p if p.starts_with("/static/") => "/static/*",
        _ => "unmatched",
    }
}

struct HeaderExtractor<'a>(&'a HeaderMap);

impl Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|v| v.to_str().ok())
    }
    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(HeaderName::as_str).collect()
    }
}

async fn entry(State(state): State<Arc<AppState>>, req: Request) -> Response<Body> {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    if QUIET.contains(&path.as_str()) {
        return handle(&state, req).await;
    }

    let parent = opentelemetry::global::get_text_map_propagator(|p| p.extract(&HeaderExtractor(req.headers())));
    let tracer = opentelemetry::global::tracer("inventory-ui");
    let route = route_of(&path);
    let span = tracer
        .span_builder(format!("{method} {route}"))
        .with_kind(SpanKind::Server)
        .with_attributes([
            KeyValue::new("http.request.method", method.to_string()),
            KeyValue::new("url.path", path.clone()),
            KeyValue::new("http.route", route),
        ])
        .start_with_context(&tracer, &parent);
    let cx = parent.with_span(span);

    let res = match tokio::time::timeout(PAGE_TIMEOUT, handle(&state, req)).with_context(cx.clone()).await {
        Ok(res) => res,
        Err(_) => {
            let _guard = cx.clone().attach();
            state.log.error("request timed out", json!({ "path": path }));
            page(StatusCode::INTERNAL_SERVER_ERROR, render::failure("The server took too long to build this page. It is logged."), method == Method::HEAD)
        }
    };

    let status = res.status().as_u16();
    let span = cx.span();
    span.set_attribute(KeyValue::new("http.response.status_code", i64::from(status)));
    if status >= 500 {
        span.set_status(Status::error(""));
    }
    {
        let _guard = cx.clone().attach();
        let duration_ms = (started.elapsed().as_micros() as f64) / 1000.0;
        state.log.info("request", json!({ "method": method.as_str(), "path": path, "status": status, "duration_ms": duration_ms }));
    }
    span.end();
    res
}

async fn handle(state: &AppState, req: Request) -> Response<Body> {
    let path = req.uri().path();
    let head = req.method() == Method::HEAD;

    if path == "/healthz" {
        return text(StatusCode::OK, "ok\n", head, &no_store());
    }
    if path == "/readyz" {
        // Ready while the server is not stopping. The Kubernetes API is not a readiness
        // condition: without it the pages still render, with live data marked unknown
        return if state.shutting_down.load(Ordering::Relaxed) {
            text(StatusCode::SERVICE_UNAVAILABLE, "shutting down\n", head, &no_store())
        } else {
            text(StatusCode::OK, "ready\n", head, &no_store())
        };
    }
    if req.method() != Method::GET && !head {
        return text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n", false, &[(header::ALLOW, "GET, HEAD".into())]);
    }

    let token = req.headers().get("cf-access-jwt-assertion").and_then(|v| v.to_str().ok());
    let user = match state.access.verify(token).await {
        AccessResult::Allowed { email } => email,
        AccessResult::Denied { reason } => {
            state.log.warn("access denied", json!({ "path": path, "reason": reason }));
            return text(StatusCode::FORBIDDEN, "Forbidden: sign in through Cloudflare Access.\n", head, &no_store());
        }
    };

    if let Some(file) = state.statics.get(path) {
        let etag = file.etag.clone();
        if req.headers().get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
            return response(StatusCode::NOT_MODIFIED, None, Vec::new(), true, &[(header::ETAG, etag)]);
        }
        // The stylesheet URL carries its content hash, so a long cache is safe
        return response(
            StatusCode::OK,
            Some(file.content_type),
            file.body.to_vec(),
            head,
            &[(header::ETAG, etag), (header::CACHE_CONTROL, "private, max-age=86400".into())],
        );
    }

    let snapshot = state.cache.get().await;
    let now = (state.now)();
    let model = model::build(&snapshot, &state.inventory, now);
    let ctx = PageContext {
        model: &model,
        inventory: &state.inventory,
        user: user.as_deref(),
        version: &state.version,
        commit: &state.commit,
        cluster_name: &state.cluster_name,
        now,
        style_version: &state.style_version,
    };

    match path {
        "/" => return page(StatusCode::OK, render::home(&ctx), head),
        "/platform" => return page(StatusCode::OK, render::platform(&ctx), head),
        "/docs" => return page(StatusCode::OK, render::doc_index(&ctx), head),
        _ => {}
    }
    if let Some(id) = path.strip_prefix("/apps/").filter(|id| is_slug(id))
        && let Some(app) = model.apps.iter().find(|a| a.id == id)
    {
        return page(StatusCode::OK, render::app(&ctx, app), head);
    }
    if let Some(slug) = path.strip_prefix("/docs/").filter(|s| is_slug(s))
        && let Some(section) = state.inventory.section(slug)
    {
        // An application's section lives on its application page
        if let Some(app_id) = &section.app_id {
            return response(StatusCode::MOVED_PERMANENTLY, None, Vec::new(), true, &[(header::LOCATION, format!("/apps/{app_id}"))]);
        }
        return page(StatusCode::OK, render::doc(&ctx, section), head);
    }
    page(StatusCode::NOT_FOUND, render::not_found(&ctx), head)
}

fn is_slug(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
