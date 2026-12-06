//! Read-only access to the Kubernetes API with the pod's service account. The ClusterRole grants
//! `list` on exactly the resources below; Secrets and ConfigMaps are never requested.
//!
//! A snapshot lists every resource in parallel. A resource that fails (forbidden, timeout, CRD not
//! installed) is recorded as an error for that resource only, so one problem never blanks the
//! page. Snapshots are cached for a TTL, and requests that arrive while one is being taken wait
//! for it instead of starting their own.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::context::FutureExt as _;
use opentelemetry::trace::{Span, SpanKind, Status, TraceContextExt, Tracer};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::time::{Clock, Time};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    Namespaces,
    Nodes,
    Pods,
    Deployments,
    Statefulsets,
    Cronjobs,
    Jobs,
    Ingresses,
    Certificates,
    Kustomizations,
    Gitrepositories,
    Clusters,
    Backups,
    Scheduledbackups,
}

impl Resource {
    pub const ALL: [Resource; 14] = [
        Resource::Namespaces,
        Resource::Nodes,
        Resource::Pods,
        Resource::Deployments,
        Resource::Statefulsets,
        Resource::Cronjobs,
        Resource::Jobs,
        Resource::Ingresses,
        Resource::Certificates,
        Resource::Kustomizations,
        Resource::Gitrepositories,
        Resource::Clusters,
        Resource::Backups,
        Resource::Scheduledbackups,
    ];

    /// The plural name, as `kubectl get` and the fixture files use it
    pub fn name(self) -> &'static str {
        match self {
            Resource::Namespaces => "namespaces",
            Resource::Nodes => "nodes",
            Resource::Pods => "pods",
            Resource::Deployments => "deployments",
            Resource::Statefulsets => "statefulsets",
            Resource::Cronjobs => "cronjobs",
            Resource::Jobs => "jobs",
            Resource::Ingresses => "ingresses",
            Resource::Certificates => "certificates",
            Resource::Kustomizations => "kustomizations",
            Resource::Gitrepositories => "gitrepositories",
            Resource::Clusters => "clusters",
            Resource::Backups => "backups",
            Resource::Scheduledbackups => "scheduledbackups",
        }
    }

    /// The cluster-wide list path
    pub fn path(self) -> &'static str {
        match self {
            Resource::Namespaces => "/api/v1/namespaces",
            Resource::Nodes => "/api/v1/nodes",
            Resource::Pods => "/api/v1/pods",
            Resource::Deployments => "/apis/apps/v1/deployments",
            Resource::Statefulsets => "/apis/apps/v1/statefulsets",
            Resource::Cronjobs => "/apis/batch/v1/cronjobs",
            Resource::Jobs => "/apis/batch/v1/jobs",
            Resource::Ingresses => "/apis/networking.k8s.io/v1/ingresses",
            Resource::Certificates => "/apis/cert-manager.io/v1/certificates",
            Resource::Kustomizations => "/apis/kustomize.toolkit.fluxcd.io/v1/kustomizations",
            Resource::Gitrepositories => "/apis/source.toolkit.fluxcd.io/v1/gitrepositories",
            Resource::Clusters => "/apis/postgresql.cnpg.io/v1/clusters",
            Resource::Backups => "/apis/postgresql.cnpg.io/v1/backups",
            Resource::Scheduledbackups => "/apis/postgresql.cnpg.io/v1/scheduledbackups",
        }
    }
}

impl fmt::Display for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub taken_at: Time,
    /// Every resource has an entry; one that failed is empty
    pub items: BTreeMap<Resource, Vec<Value>>,
    /// Resources that could not be listed, with a short reason (no response bodies, no tokens)
    pub errors: BTreeMap<Resource, String>,
}

impl Snapshot {
    pub fn get(&self, resource: Resource) -> &[Value] {
        self.items.get(&resource).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// A short reason, safe to show on a page
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KubeError(pub String);

impl fmt::Display for KubeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KubeError {}

pub type ListFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<Value>, KubeError>> + Send + 'a>>;

pub trait Lister: Send + Sync {
    fn list(&self, resource: Resource) -> ListFuture<'_>;
}

fn items_of(body: &[u8], what: &str) -> Result<Vec<Value>, KubeError> {
    let parsed: Value = serde_json::from_slice(body).map_err(|_| KubeError("the answer was not valid JSON".into()))?;
    match parsed {
        Value::Object(mut map) => match map.remove("items") {
            Some(Value::Array(items)) => Ok(items),
            _ => Err(KubeError(format!("{what} has no items"))),
        },
        _ => Err(KubeError(format!("{what} has no items"))),
    }
}

// ---------------------------------------------------------------- in the cluster

const SA_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// Lists from the API server the pod runs on (KUBERNETES_SERVICE_HOST and the service account)
pub struct InCluster {
    base: String,
    token_file: PathBuf,
    client: reqwest::Client,
}

impl InCluster {
    pub fn from_env() -> Result<Self, String> {
        let host = std::env::var("KUBERNETES_SERVICE_HOST").map_err(|_| "KUBERNETES_SERVICE_HOST is not set: not running in a pod".to_owned())?;
        let port = std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".into());
        Self::new(&host, &port, Path::new(SA_DIR))
    }

    pub fn new(host: &str, port: &str, sa_dir: &Path) -> Result<Self, String> {
        use rustls::pki_types::CertificateDer;
        use rustls::pki_types::pem::PemObject;

        let ca_file = sa_dir.join("ca.crt");
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(&ca_file).map_err(|e| format!("cannot read {}: {e}", ca_file.display()))? {
            let cert = cert.map_err(|e| format!("cannot parse {}: {e}", ca_file.display()))?;
            roots.add(cert).map_err(|e| format!("cannot use {}: {e}", ca_file.display()))?;
        }
        // Only the cluster's CA is trusted for the API server
        let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .map_err(|e| format!("cannot build the Kubernetes client: {e}"))?;
        let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
        Ok(InCluster { base: format!("https://{host}:{port}"), token_file: sa_dir.join("token"), client })
    }

    async fn get(&self, resource: Resource) -> Result<Vec<Value>, KubeError> {
        // The projected token is rotated by the kubelet, so it is read again for every request
        let token = tokio::fs::read_to_string(&self.token_file).await.map_err(|_| KubeError("cannot read the service account token".into()))?;
        let mut res = self
            .client
            .get(format!("{}{}", self.base, resource.path()))
            .bearer_auth(token.trim())
            .header("accept", "application/json")
            .send()
            .await
            .map_err(request_error)?;
        let status = res.status().as_u16();
        if status != 200 {
            return Err(KubeError(status_reason(status)));
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(request_error)? {
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(KubeError("response too large".into()));
            }
            body.extend_from_slice(&chunk);
        }
        items_of(&body, "response")
    }
}

fn request_error(err: reqwest::Error) -> KubeError {
    if err.is_timeout() {
        KubeError(format!("no answer within {}s", REQUEST_TIMEOUT.as_secs()))
    } else if err.is_connect() {
        KubeError("could not connect to the API server".into())
    } else {
        KubeError("request failed".into())
    }
}

fn status_reason(status: u16) -> String {
    match status {
        401 => "HTTP 401: the service account token was refused".into(),
        403 => "HTTP 403: the ClusterRole does not allow listing this".into(),
        404 => "HTTP 404: this resource type is not installed".into(),
        _ => format!("HTTP {status}"),
    }
}

impl Lister for InCluster {
    fn list(&self, resource: Resource) -> ListFuture<'_> {
        Box::pin(async move {
            let tracer = opentelemetry::global::tracer("inventory-ui");
            let mut span = tracer
                .span_builder(format!("GET {}", resource.path()))
                .with_kind(SpanKind::Client)
                .with_attributes([
                    KeyValue::new("http.request.method", "GET"),
                    KeyValue::new("url.path", resource.path()),
                    KeyValue::new("k8s.resource", resource.name()),
                ])
                .start(&tracer);
            let result = self.get(resource).await;
            if let Err(e) = &result {
                span.set_status(Status::error(e.0.clone()));
            }
            span.end();
            result
        })
    }
}

// ---------------------------------------------------------------- fixtures

/// Development and tests: `<dir>/<resource>.json` files holding `kubectl get <resource> -A -o json`
pub struct Fixtures {
    pub dir: PathBuf,
}

impl Lister for Fixtures {
    fn list(&self, resource: Resource) -> ListFuture<'_> {
        let file = self.dir.join(format!("{}.json", resource.name()));
        Box::pin(async move {
            let body = tokio::fs::read(&file).await.map_err(|_| KubeError("fixture missing".into()))?;
            items_of(&body, "fixture")
        })
    }
}

// ---------------------------------------------------------------- snapshots

pub async fn take_snapshot(lister: Arc<dyn Lister>, now: &Clock) -> Snapshot {
    let cx = opentelemetry::Context::current();
    let mut set = JoinSet::new();
    for resource in Resource::ALL {
        let lister = lister.clone();
        set.spawn(async move { (resource, lister.list(resource).await) }.with_context(cx.clone()));
    }
    let mut items = BTreeMap::new();
    let mut errors = BTreeMap::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((resource, Ok(list))) => {
                items.insert(resource, list);
            }
            Ok((resource, Err(e))) => {
                items.insert(resource, Vec::new());
                errors.insert(resource, e.0);
            }
            // A panicking lister: its resource is recorded below as failed
            Err(_) => {}
        }
    }
    for resource in Resource::ALL {
        items.entry(resource).or_insert_with(|| {
            errors.entry(resource).or_insert_with(|| "request failed".into());
            Vec::new()
        });
    }
    Snapshot { taken_at: now(), items, errors }
}

/// Keeps the last snapshot for `ttl`. One caller takes a new snapshot at a time; callers that
/// arrive meanwhile wait and get the same one.
pub struct SnapshotCache {
    lister: Arc<dyn Lister>,
    ttl: Duration,
    now: Clock,
    current: Mutex<Option<Arc<Snapshot>>>,
}

impl SnapshotCache {
    pub fn new(lister: Arc<dyn Lister>, ttl: Duration, now: Clock) -> Self {
        SnapshotCache { lister, ttl, now, current: Mutex::new(None) }
    }

    pub async fn get(&self) -> Arc<Snapshot> {
        let mut current = self.current.lock().await;
        if let Some(s) = current.as_ref() {
            let age = ((self.now)() - s.taken_at).to_std().unwrap_or(Duration::ZERO);
            if age < self.ttl {
                return s.clone();
            }
        }
        let cx = opentelemetry::Context::current();
        let tracer = opentelemetry::global::tracer("inventory-ui");
        let span = tracer.span_builder("kubernetes snapshot").with_kind(SpanKind::Internal).start_with_context(&tracer, &cx);
        let fresh = Arc::new(take_snapshot(self.lister.clone(), &self.now).with_context(cx.with_span(span)).await);
        *current = Some(fresh.clone());
        fresh
    }
}
