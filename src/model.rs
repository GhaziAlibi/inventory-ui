//! Turns a cluster snapshot and inventory.md into what the pages show, with a health level on
//! everything. Pure functions of (snapshot, inventory, now), so tests drive them with fixtures.
//!
//! Applications are found from namespaces named `<app>-staging` and `<app>-production`.
//! Everything in other namespaces belongs to the platform view.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use chrono::Duration;
use regex::Regex;
use serde_json::Value;

use crate::cron;
use crate::inventory::{Inventory, Section};
use crate::kube::{Resource, Snapshot};
use crate::time::{self, Time};

// ---------------------------------------------------------------- health levels

/// ok: fine · warn: needs a look · bad: broken · unknown: could not tell · idle: nothing to judge yet
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Ok,
    Warn,
    Bad,
    Unknown,
    Idle,
}

impl Level {
    fn rank(self) -> u8 {
        match self {
            Level::Idle => 0,
            Level::Ok => 1,
            Level::Unknown => 2,
            Level::Warn => 3,
            Level::Bad => 4,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Bad => "bad",
            Level::Unknown => "unknown",
            Level::Idle => "idle",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Ok => "OK",
            Level::Warn => "Needs a look",
            Level::Bad => "Broken",
            Level::Unknown => "Unknown",
            Level::Idle => "Nothing to check yet",
        }
    }

    /// Worth listing as a problem
    pub fn is_problem(self) -> bool {
        matches!(self, Level::Bad | Level::Warn | Level::Unknown)
    }
}

/// The most serious level, or `empty` when there is none
pub fn worst(levels: impl IntoIterator<Item = Level>, empty: Level) -> Level {
    levels.into_iter().reduce(|a, b| if b.rank() > a.rank() { b } else { a }).unwrap_or(empty)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub level: Level,
    /// Short status, e.g. "Ready" or "last run failed"
    pub text: String,
    /// Longer explanation, shown under the status when present
    pub detail: Option<String>,
}

impl Check {
    fn new(level: Level, text: impl Into<String>) -> Self {
        Check { level, text: text.into(), detail: None }
    }
    fn detail(level: Level, text: impl Into<String>, detail: Option<String>) -> Self {
        Check { level, text: text.into(), detail }
    }
}

// ---------------------------------------------------------------- views

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvName {
    Staging,
    Production,
}

impl EnvName {
    pub const ALL: [EnvName; 2] = [EnvName::Staging, EnvName::Production];

    pub fn as_str(self) -> &'static str {
        match self {
            EnvName::Staging => "staging",
            EnvName::Production => "production",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EnvName::Staging => "STAGING",
            EnvName::Production => "PRODUCTION",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub r#ref: String,
    pub sha: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FluxView {
    pub name: String,
    pub path: Option<String>,
    pub source: Option<String>,
    pub suspended: bool,
    pub status: Check,
    pub revision: Option<Revision>,
    /// When Ready last changed state
    pub since: Option<Time>,
}

#[derive(Debug, Clone)]
pub struct Restart {
    pub reason: String,
    pub at: Option<Time>,
}

#[derive(Debug, Clone)]
pub struct PodView {
    pub name: String,
    pub phase: String,
    pub ready: String,
    pub restarts: i64,
    /// Why the last container restart happened, and when
    pub last_restart: Option<Restart>,
    pub started_at: Option<Time>,
    pub status: Check,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub digest: String,
    pub pods: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerView {
    pub name: String,
    /// Repository, without tag or digest
    pub repository: String,
    pub tag: Option<String>,
    /// Digest the manifest pins, if any
    pub digest: Option<String>,
    /// Digests the pods are actually running, with how many pods run each
    pub running: Vec<Running>,
    /// A pod runs a digest other than the pinned one
    pub drift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadKind {
    Deployment,
    StatefulSet,
}

#[derive(Debug, Clone)]
pub struct WorkloadView {
    pub kind: WorkloadKind,
    pub name: String,
    pub component: Option<String>,
    pub desired: i64,
    pub ready: i64,
    pub status: Check,
    pub containers: Vec<ContainerView>,
    pub pods: Vec<PodView>,
}

#[derive(Debug, Clone)]
pub struct CertView {
    pub namespace: String,
    pub name: String,
    pub dns_names: Vec<String>,
    pub issuer: Option<String>,
    pub not_after: Option<Time>,
    pub renewal_time: Option<Time>,
    pub days_left: Option<i64>,
    pub status: Check,
}

impl CertView {
    pub fn same(&self, other: &CertView) -> bool {
        self.namespace == other.namespace && self.name == other.name
    }
}

#[derive(Debug, Clone)]
pub struct HostView {
    pub host: String,
    pub paths: Vec<String>,
    pub ingresses: Vec<String>,
    pub certificate: Option<CertView>,
}

#[derive(Debug, Clone)]
pub struct BackupView {
    pub name: String,
    pub phase: String,
    pub started_at: Option<Time>,
    pub stopped_at: Option<Time>,
    pub error: Option<String>,
    pub scheduled: bool,
}

#[derive(Debug, Clone)]
pub struct ScheduleView {
    pub name: String,
    pub spec: Option<String>,
    pub next: Option<Time>,
    pub last: Option<Time>,
    pub suspended: bool,
}

#[derive(Debug, Clone)]
pub struct DatabaseView {
    pub name: String,
    pub instances: i64,
    pub ready_instances: i64,
    pub primary: Option<String>,
    pub postgres: Option<String>,
    pub phase: Option<String>,
    pub status: Check,
    pub archiving: Check,
    pub backups: Check,
    pub latest_backup: Option<BackupView>,
    pub last_good_backup: Option<BackupView>,
    pub schedule: Option<ScheduleView>,
    pub pods: Vec<PodView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobResult {
    Succeeded,
    Failed,
    Running,
}

#[derive(Debug, Clone)]
pub struct JobView {
    pub name: String,
    pub result: JobResult,
    pub started_at: Option<Time>,
    pub finished_at: Option<Time>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CronJobView {
    pub namespace: String,
    pub name: String,
    pub component: Option<String>,
    pub schedule: String,
    pub suspended: bool,
    pub last_scheduled: Option<Time>,
    pub last_success: Option<Time>,
    pub next: Option<Time>,
    pub active: usize,
    pub last_job: Option<JobView>,
    pub status: Check,
}

#[derive(Debug, Clone)]
pub struct EnvView {
    pub env: EnvName,
    pub namespace: String,
    pub level: Level,
    pub flux: Option<FluxView>,
    pub workloads: Vec<WorkloadView>,
    /// Pods that belong to no Deployment, StatefulSet, database or Job
    pub other_pods: Vec<PodView>,
    pub hosts: Vec<HostView>,
    pub certificates: Vec<CertView>,
    pub databases: Vec<DatabaseView>,
    pub cronjobs: Vec<CronJobView>,
    /// Short list of what is not ok, for the cards on the home page
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Envs {
    pub staging: Option<EnvView>,
    pub production: Option<EnvView>,
}

impl Envs {
    pub fn get(&self, env: EnvName) -> Option<&EnvView> {
        match env {
            EnvName::Staging => self.staging.as_ref(),
            EnvName::Production => self.production.as_ref(),
        }
    }

    /// The environments present, staging first
    pub fn iter(&self) -> impl Iterator<Item = &EnvView> {
        self.staging.iter().chain(self.production.iter())
    }

    pub fn is_empty(&self) -> bool {
        self.staging.is_none() && self.production.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct AppView<'a> {
    pub id: String,
    pub name: String,
    pub section: Option<&'a Section>,
    pub envs: Envs,
    pub level: Level,
}

#[derive(Debug, Clone)]
pub struct NodeView {
    pub name: String,
    pub status: Check,
    pub pressures: Vec<String>,
    pub kubelet: Option<String>,
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub runtime: Option<String>,
    pub arch: Option<String>,
    pub cpu: Option<String>,
    pub memory_gib: Option<f64>,
    pub pod_capacity: Option<u32>,
    pub pods: usize,
    pub addresses: Vec<String>,
    pub created_at: Option<Time>,
}

#[derive(Debug, Clone)]
pub struct NamespaceGroup {
    pub namespace: String,
    pub level: Level,
    pub workloads: Vec<WorkloadView>,
    pub other_pods: Vec<PodView>,
}

#[derive(Debug, Clone)]
pub struct SourceView {
    pub name: String,
    pub url: Option<String>,
    pub r#ref: Option<String>,
    pub revision: Option<Revision>,
    pub status: Check,
}

#[derive(Debug, Clone)]
pub struct PlatformView {
    pub level: Level,
    pub nodes: Vec<NodeView>,
    pub flux: Vec<FluxView>,
    pub sources: Vec<SourceView>,
    pub namespaces: Vec<NamespaceGroup>,
    pub hosts: Vec<HostView>,
    pub certificates: Vec<CertView>,
    pub cronjobs: Vec<CronJobView>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Model<'a> {
    pub taken_at: Time,
    pub errors: BTreeMap<Resource, String>,
    pub apps: Vec<AppView<'a>>,
    pub platform: PlatformView,
    pub docs: Vec<&'a Section>,
    pub level: Level,
}

// ---------------------------------------------------------------- safe field access

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
fn is(v: &Value, expected: &str) -> bool {
    v.as_str() == Some(expected)
}
fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
}
fn yes(v: &Value) -> bool {
    v.as_bool() == Some(true)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn date(v: &Value) -> Option<Time> {
    v.as_str().and_then(time::parse)
}
fn has_fields(v: &Value) -> bool {
    v.as_object().is_some_and(|o| !o.is_empty())
}
fn name_of(o: &Value) -> String {
    text(&o["metadata"]["name"]).unwrap_or_else(|| "?".into())
}
fn ns_of(o: &Value) -> &str {
    o["metadata"]["namespace"].as_str().unwrap_or("")
}
fn label(o: &Value, key: &str) -> Option<String> {
    text(&o["metadata"]["labels"][key])
}
fn condition<'v>(o: &'v Value, kind: &str) -> Option<&'v Value> {
    list(&o["status"]["conditions"]).iter().find(|c| is(&c["type"], kind))
}
fn owned_by(o: &Value, kind: &str, name: Option<&str>) -> bool {
    list(&o["metadata"]["ownerReferences"]).iter().any(|r| is(&r["kind"], kind) && name.is_none_or(|n| is(&r["name"], n)))
}
fn by_namespace<'v>(items: &'v [Value], ns: &str) -> Vec<&'v Value> {
    items.iter().filter(|o| ns_of(o) == ns).collect()
}
fn millis(t: Option<Time>) -> i64 {
    t.map(|t| t.timestamp_millis()).unwrap_or(0)
}

// ---------------------------------------------------------------- images and revisions

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub repository: String,
    pub tag: Option<String>,
    pub digest: Option<String>,
}

pub fn split_image(reference: &str) -> ImageRef {
    let (name, digest) = match reference.split_once('@') {
        Some((n, d)) => (n, Some(d.to_owned())),
        None => (reference, None),
    };
    let slash = name.rfind('/');
    match name.rfind(':') {
        Some(colon) if slash.is_none_or(|s| colon > s) => ImageRef { repository: name[..colon].into(), tag: Some(name[colon + 1..].into()), digest },
        _ => ImageRef { repository: name.into(), tag: None, digest },
    }
}

static REVISION_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?)@sha1:([0-9a-f]{40})$").unwrap());
static REVISION_SHA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:sha1:)?([0-9a-f]{40})$").unwrap());
static GITHUB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:ssh://git@|https://|git@)github\.com[/:]([\w.-]+)/([\w.-]+?)(?:\.git)?/?$").unwrap());
static RUNNING_DIGEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(sha256:[0-9a-f]{64})$").unwrap());
static ENV_NS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([a-z0-9][a-z0-9-]*?)-(staging|production)$").unwrap());
static MEMORY_KI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)Ki$").unwrap());

/// "main@sha1:69e3f44..." → ref main, sha 69e3f44... and a commit link when the source is on GitHub
pub fn parse_revision(revision: Option<&str>, source_url: Option<&str>) -> Option<Revision> {
    let revision = revision.filter(|r| !r.is_empty())?;
    let (r#ref, sha) = if let Some(m) = REVISION_REF.captures(revision) {
        (m[1].to_owned(), m[2].to_owned())
    } else if let Some(m) = REVISION_SHA.captures(revision) {
        (String::new(), m[1].to_owned())
    } else {
        return Some(Revision { r#ref: revision.into(), sha: String::new(), url: None });
    };
    let url = github_commit_url(source_url, &sha);
    Some(Revision { r#ref, sha, url })
}

pub fn github_commit_url(source_url: Option<&str>, sha: &str) -> Option<String> {
    let m = GITHUB.captures(source_url?)?;
    Some(format!("https://github.com/{}/{}/commit/{sha}", &m[1], &m[2]))
}

// ---------------------------------------------------------------- pieces

fn flux_view(ks: &Value, sources: &[Value]) -> FluxView {
    let ready = condition(ks, "Ready");
    let suspended = yes(&ks["spec"]["suspend"]);
    let source_ref = &ks["spec"]["sourceRef"];
    let source_name = text(&source_ref["name"]);
    let source_ns = text(&source_ref["namespace"]).unwrap_or_else(|| ns_of(ks).to_owned());
    let source = sources.iter().find(|s| Some(name_of(s)) == source_name && ns_of(s) == source_ns);
    let reason = ready.and_then(|r| text(&r["reason"])).unwrap_or_else(|| "no Ready condition".into());
    let message = ready.and_then(|r| text(&r["message"]));
    let state = ready.and_then(|r| r["status"].as_str());
    let status = if suspended {
        Check::detail(Level::Warn, "suspended", Some("Flux does not apply changes while suspended".into()))
    } else if state == Some("True") {
        Check::new(Level::Ok, "Ready")
    } else if state == Some("False") {
        Check::detail(Level::Bad, reason, message)
    } else if state == Some("Unknown") {
        let text = if reason == "Progressing" { "reconciling".to_owned() } else { reason };
        Check::detail(Level::Warn, text, message)
    } else {
        Check::new(Level::Unknown, reason)
    };
    FluxView {
        name: name_of(ks),
        path: text(&ks["spec"]["path"]),
        source: source_name,
        suspended,
        status,
        revision: parse_revision(ks["status"]["lastAppliedRevision"].as_str(), source.and_then(|s| s["spec"]["url"].as_str())),
        since: ready.and_then(|r| date(&r["lastTransitionTime"])),
    }
}

const BAD_WAITING: [&str; 7] =
    ["CrashLoopBackOff", "ImagePullBackOff", "ErrImagePull", "CreateContainerConfigError", "CreateContainerError", "InvalidImageName", "RunContainerError"];

fn pod_view(pod: &Value, now: Time) -> PodView {
    let st = &pod["status"];
    let statuses = list(&st["containerStatuses"]);
    let phase = text(&st["phase"]).unwrap_or_else(|| "Unknown".into());
    let ready_count = statuses.iter().filter(|c| yes(&c["ready"])).count();
    let restarts: i64 = statuses.iter().map(|c| int(&c["restartCount"]).unwrap_or(0)).sum();
    let mut last_restart: Option<Restart> = None;
    for c in statuses {
        let t = &c["lastState"]["terminated"];
        let at = date(&t["finishedAt"]);
        let newer = match &last_restart {
            None => true,
            Some(prev) => matches!((at, prev.at), (Some(a), Some(b)) if a > b),
        };
        if has_fields(t) && newer {
            let reason = text(&t["reason"]).unwrap_or_else(|| format!("exit {}", int(&t["exitCode"]).map(|n| n.to_string()).unwrap_or_else(|| "?".into())));
            last_restart = Some(Restart { reason, at });
        }
    }
    let waiting = statuses.iter().find_map(|c| text(&c["state"]["waiting"]["reason"]));
    let started_at = date(&st["startTime"]);

    let mut status = if phase == "Succeeded" {
        Check::new(Level::Idle, "completed")
    } else if phase == "Failed" {
        Check::detail(Level::Bad, "failed", text(&st["reason"]).or_else(|| text(&st["message"])))
    } else if let Some(w) = waiting.as_deref().filter(|w| BAD_WAITING.contains(w)) {
        Check::new(Level::Bad, w)
    } else if phase == "Pending" {
        Check::new(Level::Warn, waiting.clone().unwrap_or_else(|| "pending".into()))
    } else if phase == "Running" && !statuses.is_empty() && ready_count == statuses.len() {
        Check::new(Level::Ok, "running")
    } else if phase == "Running" {
        // A pod that just started may not be ready yet; after two minutes it is a problem
        let young = started_at.is_some_and(|s| now - s < Duration::minutes(2));
        Check::new(if young { Level::Warn } else { Level::Bad }, "not ready")
    } else {
        Check::new(Level::Unknown, phase.clone())
    };
    // A restart in the last 24 hours is worth a look even when the pod is running again
    if status.level == Level::Ok
        && let Some(r) = &last_restart
        && r.at.is_some_and(|at| now - at < Duration::days(1))
    {
        let plural = if restarts == 1 { "" } else { "s" };
        status = Check::detail(Level::Warn, "restarted recently", Some(format!("{}, {restarts} restart{plural} in total", r.reason)));
    }
    PodView { name: name_of(pod), phase, ready: format!("{ready_count}/{}", statuses.len()), restarts, last_restart, started_at, status }
}

/// Digest in a container status imageID ("ghcr.io/x/y@sha256:..." or "docker-pullable://...@sha256:...")
fn running_digest(image_id: Option<&str>) -> Option<String> {
    RUNNING_DIGEST.captures(image_id?).map(|m| m[1].to_owned())
}

fn workload_view(kind: WorkloadKind, wl: &Value, pods: &[&Value], now: Time) -> WorkloadView {
    let sp = &wl["spec"];
    let st = &wl["status"];
    let desired = int(&sp["replicas"]).unwrap_or(1);
    let ready = int(&st["readyReplicas"]).unwrap_or(0);
    let updated = int(&st["updatedReplicas"]).unwrap_or(0);
    let total = int(&st["replicas"]).unwrap_or(0);
    let pod_views: Vec<PodView> = pods.iter().map(|p| pod_view(p, now)).collect();

    let containers: Vec<ContainerView> = list(&sp["template"]["spec"]["containers"])
        .iter()
        .map(|c| {
            let image = split_image(c["image"].as_str().unwrap_or(""));
            let mut running: Vec<Running> = Vec::new();
            for pod in pods {
                let cs = list(&pod["status"]["containerStatuses"]).iter().find(|s| s["name"] == c["name"]);
                if let Some(d) = running_digest(cs.and_then(|s| s["imageID"].as_str())) {
                    match running.iter_mut().find(|r| r.digest == d) {
                        Some(r) => r.pods += 1,
                        None => running.push(Running { digest: d, pods: 1 }),
                    }
                }
            }
            let drift = image.digest.as_ref().is_some_and(|pinned| running.iter().any(|r| &r.digest != pinned));
            ContainerView {
                name: text(&c["name"]).unwrap_or_else(|| "?".into()),
                repository: image.repository,
                tag: image.tag,
                digest: image.digest,
                running,
                drift,
            }
        })
        .collect();

    let mut status = if desired == 0 {
        Check::new(Level::Idle, "scaled to 0")
    } else if ready >= desired && updated >= desired && total <= desired {
        Check::new(Level::Ok, format!("{ready}/{desired} ready"))
    } else if ready >= desired {
        Check::detail(Level::Warn, "rolling out", Some(format!("{updated} of {desired} updated, {total} running")))
    } else {
        Check::new(if ready == 0 { Level::Bad } else { Level::Warn }, format!("{ready}/{desired} ready"))
    };
    if status.level == Level::Ok && containers.iter().any(|c| c.drift) {
        status = Check::detail(Level::Warn, "image drift", Some("A pod runs a different digest from the one the manifest pins".into()));
    }
    let pod_level = worst(pod_views.iter().map(|p| p.status.level), Level::Idle);
    if pod_level.rank() > status.level.rank()
        && let Some(p) = pod_views.iter().find(|v| v.status.level == pod_level)
    {
        status = Check::detail(pod_level, format!("pod {}", p.status.text), p.status.detail.clone());
    }

    WorkloadView { kind, name: name_of(wl), component: label(wl, "app.kubernetes.io/component"), desired, ready, status, containers, pods: pod_views }
}

pub fn cert_view(cert: &Value, now: Time) -> CertView {
    let st = &cert["status"];
    let ready = condition(cert, "Ready");
    let state = ready.and_then(|r| r["status"].as_str());
    let not_after = date(&st["notAfter"]);
    let renewal_time = date(&st["renewalTime"]);
    // Whole days, rounded down as Math.floor does (also for a negative difference)
    let days_left = not_after.map(|t| (t - now).num_milliseconds().div_euclid(86_400_000));
    let status = if not_after.is_some_and(|t| t <= now) {
        Check::new(Level::Bad, "expired")
    } else if state == Some("False") {
        Check::detail(Level::Bad, ready.and_then(|r| text(&r["reason"])).unwrap_or_else(|| "not ready".into()), ready.and_then(|r| text(&r["message"])))
    } else if let Some(d) = days_left.filter(|d| *d < 14) {
        Check::detail(Level::Warn, format!("expires in {d} d"), Some("cert-manager should have renewed it by now".into()))
    } else if renewal_time.is_some_and(|r| now > r + Duration::days(1)) {
        Check::detail(Level::Warn, "renewal overdue", Some("The renewal time passed more than a day ago".into()))
    } else if state == Some("True") {
        Check::new(Level::Ok, days_left.map(|d| format!("{d} d left")).unwrap_or_else(|| "valid".into()))
    } else {
        Check::new(Level::Unknown, ready.and_then(|r| text(&r["reason"])).unwrap_or_else(|| "no Ready condition".into()))
    };
    CertView {
        namespace: ns_of(cert).to_owned(),
        name: name_of(cert),
        dns_names: list(&cert["spec"]["dnsNames"]).iter().filter_map(|d| d.as_str().map(str::to_owned)).collect(),
        issuer: text(&cert["spec"]["issuerRef"]["name"]),
        not_after,
        renewal_time,
        days_left,
        status,
    }
}

fn host_views(ingresses: &[&Value], certs: &[CertView]) -> Vec<HostView> {
    let mut hosts: Vec<HostView> = Vec::new();
    for ing in ingresses {
        let sp = &ing["spec"];
        let tls = list(&sp["tls"]);
        let ing_name = name_of(ing);
        for rule in list(&sp["rules"]) {
            let Some(host) = text(&rule["host"]) else { continue };
            let index = match hosts.iter().position(|h| h.host == host) {
                Some(i) => i,
                None => {
                    let secret = tls.iter().find(|t| list(&t["hosts"]).iter().any(|h| h.as_str() == Some(&host))).and_then(|t| text(&t["secretName"]));
                    // cert-manager names the Secret after spec.secretName; ingress-shim names the Certificate after the Secret
                    let certificate =
                        certs.iter().find(|c| c.namespace == ns_of(ing) && (Some(&c.name) == secret.as_ref() || c.dns_names.contains(&host))).cloned();
                    hosts.push(HostView { host: host.clone(), paths: Vec::new(), ingresses: Vec::new(), certificate });
                    hosts.len() - 1
                }
            };
            let view = &mut hosts[index];
            if !view.ingresses.contains(&ing_name) {
                view.ingresses.push(ing_name.clone());
            }
            for p in list(&rule["http"]["paths"]) {
                let path = text(&p["path"]).unwrap_or_else(|| "/".into());
                if !view.paths.contains(&path) {
                    view.paths.push(path);
                }
            }
        }
    }
    hosts.sort_by(|a, b| a.host.len().cmp(&b.host.len()).then_with(|| a.host.cmp(&b.host)));
    hosts
}

fn backup_view(b: &Value) -> BackupView {
    let st = &b["status"];
    BackupView {
        name: name_of(b),
        phase: text(&st["phase"]).unwrap_or_else(|| "pending".into()),
        started_at: date(&st["startedAt"]),
        stopped_at: date(&st["stoppedAt"]),
        error: text(&st["error"]),
        scheduled: owned_by(b, "ScheduledBackup", None),
    }
}

fn backup_time(b: &Value) -> i64 {
    millis(date(&b["status"]["startedAt"]).or_else(|| date(&b["metadata"]["creationTimestamp"])))
}

fn is_running(b: &Value) -> bool {
    let phase = b["status"]["phase"].as_str().unwrap_or("pending");
    phase != "completed" && phase != "failed"
}

struct NamespaceData<'v> {
    pods: Vec<&'v Value>,
    backups: Vec<&'v Value>,
    scheduled: Vec<&'v Value>,
    backups_error: Option<String>,
}

fn database_view(cluster: &Value, ns: &NamespaceData, now: Time) -> DatabaseView {
    let name = name_of(cluster);
    let sp = &cluster["spec"];
    let st = &cluster["status"];
    let instances = int(&sp["instances"]).unwrap_or(1);
    let ready_instances = int(&st["readyInstances"]).unwrap_or(0);
    let ready = condition(cluster, "Ready");
    let phase = text(&st["phase"]);
    let pods: Vec<PodView> = ns.pods.iter().filter(|p| label(p, "cnpg.io/cluster").as_deref() == Some(&name)).map(|p| pod_view(p, now)).collect();
    let postgres = split_image(sp["imageName"].as_str().unwrap_or("")).tag;

    let mut status = if ready.is_some_and(|r| is(&r["status"], "True")) && ready_instances >= instances {
        Check::new(Level::Ok, phase.clone().unwrap_or_else(|| "Ready".into()))
    } else if ready_instances == 0 {
        Check::detail(Level::Bad, phase.clone().unwrap_or_else(|| "not ready".into()), ready.and_then(|r| text(&r["message"])))
    } else {
        Check::detail(Level::Warn, phase.clone().unwrap_or_else(|| "degraded".into()), Some(format!("{ready_instances} of {instances} instances ready")))
    };

    // WAL archiving: the cluster's ContinuousArchiving condition
    let archiver = list(&sp["plugins"]).iter().any(|p| yes(&p["isWALArchiver"]) && p["enabled"].as_bool() != Some(false));
    let has_backup_config = archiver || has_fields(&sp["backup"]);
    let arch = condition(cluster, "ContinuousArchiving");
    let archiving = match arch.and_then(|c| c["status"].as_str()) {
        Some("True") if has_backup_config => Check::new(Level::Ok, "archiving WAL"),
        Some("True") => Check::detail(Level::Idle, "no WAL archive", Some("No backup destination is configured".into())),
        Some("False") => Check::detail(Level::Bad, "WAL archiving failing", arch.and_then(|c| text(&c["message"]).or_else(|| text(&c["reason"])))),
        _ if has_backup_config => Check::new(Level::Unknown, "no archiving status yet"),
        _ => Check::new(Level::Idle, "no WAL archive"),
    };

    let mut own: Vec<&Value> = ns.backups.iter().copied().filter(|b| b["spec"]["cluster"]["name"].as_str() == Some(&name)).collect();
    own.sort_by_key(|b| std::cmp::Reverse(backup_time(b)));
    let latest = own.first().copied();
    let last_good = own.iter().copied().find(|b| is(&b["status"]["phase"], "completed"));
    let sched = ns.scheduled.iter().copied().find(|s| s["spec"]["cluster"]["name"].as_str() == Some(&name));
    let schedule = sched.map(|s| ScheduleView {
        name: name_of(s),
        spec: text(&s["spec"]["schedule"]),
        next: date(&s["status"]["nextScheduleTime"]),
        last: date(&s["status"]["lastScheduleTime"]),
        suspended: yes(&s["spec"]["suspend"]),
    });

    let last_backup_cond = condition(cluster, "LastBackupSucceeded");
    let latest_is_other_running = matches!((latest, last_good), (Some(l), g) if g.is_none_or(|g| !std::ptr::eq(l, g)) && is_running(l));
    let backups = if let Some(err) = &ns.backups_error {
        Check::detail(Level::Unknown, "could not read backups", Some(err.clone()))
    } else if !has_backup_config && sched.is_none() {
        Check::new(Level::Idle, "no backups configured")
    } else if sched.is_none() {
        Check::detail(Level::Warn, "no ScheduledBackup", Some("Backups are configured but nothing schedules them".into()))
    } else if schedule.as_ref().is_some_and(|s| s.suspended) {
        Check::new(Level::Warn, "schedule suspended")
    } else if let Some(l) = latest.filter(|l| is(&l["status"]["phase"], "failed")) {
        Check::detail(Level::Bad, "last backup failed", text(&l["status"]["error"]))
    } else if let Some(c) = last_backup_cond.filter(|c| is(&c["status"], "False")) {
        Check::detail(Level::Bad, "last backup failed", text(&c["message"]))
    } else if schedule.as_ref().and_then(|s| s.next).is_some_and(|next| now > next + Duration::hours(1)) {
        Check::detail(Level::Warn, "scheduled run overdue", Some("The next run time passed over an hour ago".into()))
    } else if let Some(good) = last_good {
        let behind = schedule.as_ref().and_then(|s| s.last).is_some_and(|last| backup_time(good) < (last - Duration::minutes(10)).timestamp_millis());
        if behind && !latest_is_other_running {
            Check::new(Level::Warn, "last scheduled run did not complete")
        } else {
            Check::new(Level::Ok, if latest_is_other_running { "backup running" } else { "backed up" })
        }
    } else if schedule.as_ref().and_then(|s| s.last).is_some() {
        Check::new(Level::Warn, "no completed backup yet")
    } else {
        Check::new(Level::Idle, "no backup yet")
    };

    status.level = worst([status.level, archiving.level, backups.level].into_iter().chain(pods.iter().map(|p| p.status.level)), Level::Idle);
    DatabaseView {
        name,
        instances,
        ready_instances,
        primary: text(&st["currentPrimary"]),
        postgres,
        phase,
        status,
        archiving,
        backups,
        latest_backup: latest.map(backup_view),
        last_good_backup: last_good.map(backup_view),
        schedule,
        pods,
    }
}

pub fn cron_job_view(cj: &Value, jobs: &[&Value], now: Time) -> CronJobView {
    let sp = &cj["spec"];
    let st = &cj["status"];
    let schedule = sp["schedule"].as_str().unwrap_or("").to_owned();
    let suspended = yes(&sp["suspend"]);
    let last_scheduled = date(&st["lastScheduleTime"]);
    let last_success = date(&st["lastSuccessfulTime"]);
    let active = list(&st["active"]).len();
    let created = date(&cj["metadata"]["creationTimestamp"]);
    let name = name_of(cj);
    // A CronJob with its own timeZone is not evaluated here: the cluster's run on UTC
    let parsed = if text(&sp["timeZone"]).is_some() { None } else { cron::parse(&schedule) };
    let next = parsed.as_ref().and_then(|c| cron::next_run(c, now));
    let expected = parsed.as_ref().and_then(|c| cron::previous_run(c, now));

    let mut own: Vec<&Value> = jobs.iter().copied().filter(|j| owned_by(j, "CronJob", Some(&name))).collect();
    own.sort_by_key(|j| std::cmp::Reverse(millis(date(&j["status"]["startTime"]))));
    let last_job = own.first().map(|job| {
        let failed = condition(job, "Failed").filter(|c| is(&c["status"], "True"));
        let complete = condition(job, "Complete").is_some_and(|c| is(&c["status"], "True"));
        JobView {
            name: name_of(job),
            result: if complete {
                JobResult::Succeeded
            } else if failed.is_some() {
                JobResult::Failed
            } else {
                JobResult::Running
            },
            started_at: date(&job["status"]["startTime"]),
            finished_at: date(&job["status"]["completionTime"]).or_else(|| condition(job, "Failed").and_then(|c| date(&c["lastTransitionTime"]))),
            reason: failed.and_then(|c| text(&c["message"]).or_else(|| text(&c["reason"]))),
        }
    });

    let grace = Duration::minutes(5);
    let missed = expected.is_some_and(|e| created.is_none_or(|c| e > c) && last_scheduled.is_none_or(|l| e > l + grace) && now - e > grace);
    let status = if suspended {
        Check::new(Level::Warn, "suspended")
    } else if active > 0 {
        Check::new(Level::Ok, "running now")
    } else if last_scheduled.is_none() {
        if missed { Check::new(Level::Warn, "missed its first run") } else { Check::new(Level::Idle, "not run yet") }
    } else if last_job.as_ref().is_some_and(|j| j.result == JobResult::Failed) || last_success.is_none_or(|s| Some(s) < last_scheduled) {
        Check::detail(Level::Bad, "last run failed", last_job.as_ref().and_then(|j| j.reason.clone()))
    } else if missed {
        let slot = expected.map(|e| e.format("%H:%M").to_string()).unwrap_or_default();
        Check::detail(Level::Warn, "missed a run", Some(format!("Nothing ran at the {slot} UTC slot")))
    } else {
        Check::new(Level::Ok, "last run succeeded")
    };

    CronJobView {
        namespace: ns_of(cj).to_owned(),
        name,
        component: label(cj, "app.kubernetes.io/component"),
        schedule,
        suspended,
        last_scheduled,
        last_success,
        next,
        active,
        last_job,
        status,
    }
}

/// The pods a Deployment (through its ReplicaSets) or StatefulSet owns
fn owns(pod: &Value, kind: WorkloadKind, name: &str) -> bool {
    list(&pod["metadata"]["ownerReferences"]).iter().any(|o| match kind {
        WorkloadKind::StatefulSet => is(&o["kind"], "StatefulSet") && is(&o["name"], name),
        WorkloadKind::Deployment => {
            is(&o["kind"], "ReplicaSet") && label(pod, "pod-template-hash").is_some_and(|hash| o["name"].as_str() == Some(&format!("{name}-{hash}")))
        }
    })
}

fn namespace_workloads(snapshot: &Snapshot, ns: &str, now: Time) -> (Vec<WorkloadView>, Vec<PodView>) {
    let pods = by_namespace(snapshot.get(Resource::Pods), ns);
    let mut claimed: HashSet<*const Value> = HashSet::new();
    let mut workloads = Vec::new();
    for (kind, resource) in [(WorkloadKind::Deployment, Resource::Deployments), (WorkloadKind::StatefulSet, Resource::Statefulsets)] {
        for wl in by_namespace(snapshot.get(resource), ns) {
            let name = name_of(wl);
            let own: Vec<&Value> = pods.iter().copied().filter(|p| owns(p, kind, &name)).collect();
            claimed.extend(own.iter().map(|p| *p as *const Value));
            workloads.push(workload_view(kind, wl, &own, now));
        }
    }
    let other_pods = pods
        .iter()
        .copied()
        .filter(|p| !claimed.contains(&(*p as *const Value)))
        .filter(|p| !["Job", "Cluster", "DaemonSet"].iter().any(|k| owned_by(p, k, None)))
        .map(|p| pod_view(p, now))
        .collect();
    workloads.sort_by(|a, b| a.name.cmp(&b.name));
    (workloads, other_pods)
}

fn problems_of(env: &EnvView) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |what: &str, c: &Check| {
        if c.level.is_problem() {
            out.push(format!("{what}: {}", c.text));
        }
    };
    match &env.flux {
        Some(f) => add("Flux", &f.status),
        None => add("Flux", &Check::new(Level::Bad, "no Kustomization")),
    }
    for w in &env.workloads {
        add(&w.name, &w.status);
    }
    for p in &env.other_pods {
        add(&p.name, &p.status);
    }
    for d in &env.databases {
        // The database's own state; WAL and backups are listed apart so the cause is named
        let level = if d.ready_instances >= d.instances {
            Level::Ok
        } else if d.ready_instances == 0 {
            Level::Bad
        } else {
            Level::Warn
        };
        add(&d.name, &Check::new(level, format!("{}/{} instances ready", d.ready_instances, d.instances)));
        for p in &d.pods {
            add(&p.name, &p.status);
        }
        add(&format!("{} WAL", d.name), &d.archiving);
        add(&format!("{} backups", d.name), &d.backups);
    }
    for c in &env.certificates {
        add(&format!("certificate {}", c.name), &c.status);
    }
    for j in &env.cronjobs {
        add(&j.name, &j.status);
    }
    out
}

fn env_view(env: EnvName, ns: &str, snapshot: &Snapshot, now: Time) -> EnvView {
    let flux = snapshot.get(Resource::Kustomizations).iter().find(|k| name_of(k) == ns);
    let (workloads, other_pods) = namespace_workloads(snapshot, ns, now);
    let certificates: Vec<CertView> = by_namespace(snapshot.get(Resource::Certificates), ns).into_iter().map(|c| cert_view(c, now)).collect();
    let data = NamespaceData {
        pods: by_namespace(snapshot.get(Resource::Pods), ns),
        backups: by_namespace(snapshot.get(Resource::Backups), ns),
        scheduled: by_namespace(snapshot.get(Resource::Scheduledbackups), ns),
        backups_error: snapshot.errors.get(&Resource::Backups).or_else(|| snapshot.errors.get(&Resource::Scheduledbackups)).cloned(),
    };
    let jobs = by_namespace(snapshot.get(Resource::Jobs), ns);
    let mut databases: Vec<DatabaseView> = by_namespace(snapshot.get(Resource::Clusters), ns).into_iter().map(|c| database_view(c, &data, now)).collect();
    databases.sort_by(|a, b| a.name.cmp(&b.name));
    let mut cronjobs: Vec<CronJobView> = by_namespace(snapshot.get(Resource::Cronjobs), ns).into_iter().map(|c| cron_job_view(c, &jobs, now)).collect();
    cronjobs.sort_by(|a, b| a.name.cmp(&b.name));

    let mut view = EnvView {
        env,
        namespace: ns.to_owned(),
        level: Level::Unknown,
        flux: flux.map(|f| flux_view(f, snapshot.get(Resource::Gitrepositories))),
        hosts: host_views(&by_namespace(snapshot.get(Resource::Ingresses), ns), &certificates),
        workloads,
        other_pods,
        certificates,
        databases,
        cronjobs,
        problems: Vec::new(),
    };
    let flux_level = match &view.flux {
        Some(f) => f.status.level,
        None if snapshot.errors.contains_key(&Resource::Kustomizations) => Level::Unknown,
        None => Level::Bad,
    };
    view.level = worst(
        [flux_level]
            .into_iter()
            .chain(view.workloads.iter().map(|w| w.status.level))
            .chain(view.other_pods.iter().map(|p| p.status.level))
            .chain(view.databases.iter().map(|d| d.status.level))
            .chain(view.certificates.iter().map(|c| c.status.level))
            .chain(view.cronjobs.iter().map(|j| j.status.level)),
        Level::Unknown,
    );
    view.problems = problems_of(&view);
    view
}

fn node_view(node: &Value, pods: &[Value]) -> NodeView {
    let st = &node["status"];
    let info = &st["nodeInfo"];
    let cap = &st["capacity"];
    let ready = condition(node, "Ready");
    let pressures: Vec<String> = list(&st["conditions"])
        .iter()
        .filter(|c| !is(&c["type"], "Ready") && is(&c["status"], "True"))
        .map(|c| text(&c["type"]).unwrap_or_else(|| "?".into()))
        .collect();
    let status = match ready.and_then(|r| r["status"].as_str()) {
        Some("True") if pressures.is_empty() => Check::new(Level::Ok, "Ready"),
        Some("True") => Check::new(Level::Warn, pressures.join(", ")),
        _ => Check::detail(Level::Bad, if ready.is_some() { "NotReady" } else { "no Ready condition" }, ready.and_then(|r| text(&r["message"]))),
    };
    let name = name_of(node);
    let memory_gib = cap["memory"]
        .as_str()
        .and_then(|m| MEMORY_KI.captures(m))
        .and_then(|m| m[1].parse::<f64>().ok())
        .map(|ki| (ki / 1024.0 / 1024.0 * 10.0).round() / 10.0);
    NodeView {
        status,
        pressures,
        kubelet: text(&info["kubeletVersion"]),
        os: text(&info["osImage"]),
        kernel: text(&info["kernelVersion"]),
        runtime: text(&info["containerRuntimeVersion"]),
        arch: text(&info["architecture"]),
        cpu: text(&cap["cpu"]),
        memory_gib,
        pod_capacity: cap["pods"].as_str().and_then(|p| p.parse::<u32>().ok()).filter(|p| *p > 0),
        pods: pods
            .iter()
            .filter(|p| p["spec"]["nodeName"].as_str() == Some(&name) && !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")))
            .count(),
        addresses: list(&st["addresses"])
            .iter()
            .filter(|a| is(&a["type"], "InternalIP") || is(&a["type"], "ExternalIP"))
            .filter_map(|a| text(&a["address"]))
            .collect(),
        created_at: date(&node["metadata"]["creationTimestamp"]),
        name,
    }
}

// ---------------------------------------------------------------- the whole model

/// "my-app" → "My App" (a letter after the start or a hyphen is capitalised, the hyphen becomes a space)
fn title_case(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    let mut out = String::with_capacity(id.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if i == 0 && c.is_ascii_lowercase() {
            out.push(c.to_ascii_uppercase());
        } else if c == '-' && chars.get(i + 1).is_some_and(char::is_ascii_lowercase) {
            out.push(' ');
            out.push(chars[i + 1].to_ascii_uppercase());
            i += 1;
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn source_view(s: &Value) -> SourceView {
    let ready = condition(s, "Ready");
    let r = &s["spec"]["ref"];
    let ref_text = text(&r["branch"]).or_else(|| text(&r["tag"])).or_else(|| text(&r["semver"])).or_else(|| text(&r["commit"]));
    let status = if yes(&s["spec"]["suspend"]) {
        Check::new(Level::Warn, "suspended")
    } else {
        match ready.and_then(|c| c["status"].as_str()) {
            Some("True") => Check::new(Level::Ok, "Ready"),
            Some("False") => {
                Check::detail(Level::Bad, ready.and_then(|c| text(&c["reason"])).unwrap_or_else(|| "not ready".into()), ready.and_then(|c| text(&c["message"])))
            }
            _ => Check::new(Level::Warn, ready.and_then(|c| text(&c["reason"])).unwrap_or_else(|| "no Ready condition".into())),
        }
    };
    let url = text(&s["spec"]["url"]);
    SourceView { name: name_of(s), revision: parse_revision(s["status"]["artifact"]["revision"].as_str(), url.as_deref()), url, r#ref: ref_text, status }
}

pub fn build<'a>(snapshot: &Snapshot, inventory: &'a Inventory, now: Time) -> Model<'a> {
    let namespaces: Vec<String> = snapshot.get(Resource::Namespaces).iter().map(name_of).collect();
    // id → (staging namespace, production namespace), in discovery order
    let mut found: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    for ns in &namespaces {
        let Some(m) = ENV_NS.captures(ns) else { continue };
        let id = m[1].to_owned();
        let index = match found.iter().position(|(i, _, _)| *i == id) {
            Some(i) => i,
            None => {
                found.push((id, None, None));
                found.len() - 1
            }
        };
        if &m[2] == "staging" {
            found[index].1 = Some(ns.clone());
        } else {
            found[index].2 = Some(ns.clone());
        }
    }
    // Applications described in inventory.md are listed even with nothing on the cluster yet
    for s in &inventory.sections {
        if let Some(id) = &s.app_id
            && !found.iter().any(|(i, _, _)| i == id)
        {
            found.push((id.clone(), None, None));
        }
    }
    let order: Vec<&str> = inventory.sections.iter().filter_map(|s| s.app_id.as_deref()).collect();
    let position = |id: &str| order.iter().position(|o| *o == id).unwrap_or(999);
    found.sort_by(|a, b| position(&a.0).cmp(&position(&b.0)).then_with(|| a.0.cmp(&b.0)));

    let apps: Vec<AppView> = found
        .into_iter()
        .map(|(id, staging, production)| {
            let section = inventory.app_section(&id);
            let envs = Envs {
                staging: staging.map(|ns| env_view(EnvName::Staging, &ns, snapshot, now)),
                production: production.map(|ns| env_view(EnvName::Production, &ns, snapshot, now)),
            };
            let empty = if snapshot.errors.contains_key(&Resource::Namespaces) { Level::Unknown } else { Level::Idle };
            let level = worst(envs.iter().map(|e| e.level), empty);
            AppView { name: section.map(|s| s.name.clone()).unwrap_or_else(|| title_case(&id)), id, section, envs, level }
        })
        .collect();

    let app_namespaces: HashSet<&str> = apps.iter().flat_map(|a| a.envs.iter().map(|e| e.namespace.as_str())).collect();
    let mut platform_ns: Vec<&String> = namespaces.iter().filter(|ns| !app_namespaces.contains(ns.as_str())).collect();
    platform_ns.sort();

    let groups: Vec<NamespaceGroup> = platform_ns
        .into_iter()
        .map(|ns| {
            let (workloads, other_pods) = namespace_workloads(snapshot, ns, now);
            let level = worst(workloads.iter().map(|w| w.status.level).chain(other_pods.iter().map(|p| p.status.level)), Level::Idle);
            NamespaceGroup { namespace: ns.clone(), level, workloads, other_pods }
        })
        .filter(|g| !g.workloads.is_empty() || !g.other_pods.is_empty())
        .collect();

    let mut flux: Vec<FluxView> = snapshot
        .get(Resource::Kustomizations)
        .iter()
        .filter(|k| !app_namespaces.contains(name_of(k).as_str()))
        .map(|k| flux_view(k, snapshot.get(Resource::Gitrepositories)))
        .collect();
    flux.sort_by(|a, b| a.name.cmp(&b.name));
    let sources: Vec<SourceView> = snapshot.get(Resource::Gitrepositories).iter().map(source_view).collect();
    let mut platform_certs: Vec<CertView> =
        snapshot.get(Resource::Certificates).iter().filter(|c| !app_namespaces.contains(ns_of(c))).map(|c| cert_view(c, now)).collect();
    let platform_ingresses: Vec<&Value> = snapshot.get(Resource::Ingresses).iter().filter(|i| !app_namespaces.contains(ns_of(i))).collect();
    let hosts = host_views(&platform_ingresses, &platform_certs);
    let cronjobs: Vec<CronJobView> = snapshot
        .get(Resource::Cronjobs)
        .iter()
        .filter(|c| !app_namespaces.contains(ns_of(c)))
        .map(|c| cron_job_view(c, &by_namespace(snapshot.get(Resource::Jobs), ns_of(c)), now))
        .collect();
    let nodes: Vec<NodeView> = snapshot.get(Resource::Nodes).iter().map(|n| node_view(n, snapshot.get(Resource::Pods))).collect();

    let mut problems: Vec<String> = Vec::new();
    let mut note = |what: String, c: &Check| {
        if c.level.is_problem() {
            problems.push(format!("{what}: {}", c.text));
        }
    };
    for n in &nodes {
        note(format!("node {}", n.name), &n.status);
    }
    for f in &flux {
        note(format!("Flux {}", f.name), &f.status);
    }
    for s in &sources {
        note(format!("source {}", s.name), &s.status);
    }
    for g in &groups {
        for w in &g.workloads {
            note(format!("{}/{}", g.namespace, w.name), &w.status);
        }
        for p in &g.other_pods {
            note(format!("{}/{}", g.namespace, p.name), &p.status);
        }
    }
    for c in &platform_certs {
        note(format!("certificate {}/{}", c.namespace, c.name), &c.status);
    }
    for j in &cronjobs {
        note(format!("{}/{}", j.namespace, j.name), &j.status);
    }
    // A failed list makes the platform's health unknown rather than silently green
    for (resource, error) in &snapshot.errors {
        problems.push(format!("{resource}: {error}"));
    }

    let platform_level = worst(
        nodes
            .iter()
            .map(|n| n.status.level)
            .chain(flux.iter().map(|f| f.status.level))
            .chain(sources.iter().map(|s| s.status.level))
            .chain(groups.iter().map(|g| g.level))
            .chain(platform_certs.iter().map(|c| c.status.level))
            .chain(cronjobs.iter().map(|j| j.status.level))
            .chain((!snapshot.errors.is_empty()).then_some(Level::Unknown))
            .chain(nodes.is_empty().then_some(Level::Unknown)),
        Level::Unknown,
    );

    platform_certs.sort_by_key(|c| millis(c.not_after));
    let platform = PlatformView { level: platform_level, nodes, flux, sources, namespaces: groups, hosts, certificates: platform_certs, cronjobs, problems };

    let level = worst([platform.level].into_iter().chain(apps.iter().map(|a| a.level)), Level::Unknown);
    Model {
        taken_at: snapshot.taken_at,
        errors: snapshot.errors.clone(),
        docs: inventory.sections.iter().filter(|s| s.app_id.is_none()).collect(),
        apps,
        platform,
        level,
    }
}
