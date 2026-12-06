//! The pages. Every value is escaped by maud unless wrapped in `PreEscaped` (only the rendered
//! inventory.md, which never contains raw HTML). No client-side JavaScript: the
//! Content-Security-Policy allows none.

use maud::{DOCTYPE, Markup, PreEscaped, html};

use crate::inventory::{Inventory, Section, headings_of};
use crate::model::{
    AppView, BackupView, CertView, Check, ContainerView, CronJobView, DatabaseView, EnvName, EnvView, FluxView, HostView, Level, Model, NodeView, PodView,
    Revision, WorkloadKind, WorkloadView, worst,
};
use crate::time::{Time, iso, relative, utc};

pub struct PageContext<'a> {
    pub model: &'a Model<'a>,
    pub inventory: &'a Inventory,
    /// Email from the Cloudflare Access token
    pub user: Option<&'a str>,
    pub version: &'a str,
    pub commit: &'a str,
    pub cluster_name: &'a str,
    pub now: Time,
    /// Changes whenever style.css changes, so browsers never keep an old stylesheet
    pub style_version: &'a str,
}

// ---------------------------------------------------------------- small pieces

fn dot(level: Level) -> Markup {
    html! { span class=(format!("dot dot-{}", level.as_str())) role="img" aria-label=(level.label()) title=(level.label()) {} }
}

fn check(c: &Check, detail: bool) -> Markup {
    html! {
        span class=(format!("check check-{}", c.level.as_str())) { (dot(c.level)) span.check-text { (c.text) } }
        @if detail { @if let Some(d) = &c.detail { span.check-detail { (d) } } }
    }
}

fn when(t: Option<Time>, now: Time, empty: &str) -> Markup {
    match t {
        None => html! { span.muted { (empty) } },
        Some(t) => html! { time datetime=(iso(t)) title=(utc(t)) { (relative(t, now)) } },
    }
}

fn short_digest(digest: &str) -> String {
    digest.trim_start_matches("sha256:").chars().take(12).collect()
}

fn revision(rev: Option<&Revision>, link: bool) -> Markup {
    let Some(rev) = rev else { return html! { span.muted { "—" } } };
    let label = html! {
        @if !rev.r#ref.is_empty() { span.rev-ref { (rev.r#ref) } }
        code { @if rev.sha.is_empty() { (rev.r#ref) } @else { (rev.sha.chars().take(7).collect::<String>()) } }
    };
    match (&rev.url, link) {
        (Some(url), true) => html! { a.rev href=(url) target="_blank" rel="noopener noreferrer" { (label) } },
        _ => html! { span.rev { (label) } },
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

// ---------------------------------------------------------------- layout

#[derive(Clone, Copy, PartialEq, Eq)]
enum Active {
    Home,
    Platform,
    Docs,
    None,
}

fn layout(ctx: &PageContext, title: &str, active: Active, refresh: Option<u32>, body: Markup) -> String {
    let model = ctx.model;
    // A fixed menu, however many applications there are: they are listed on the overview
    let nav = [
        ("/", Active::Home, "Overview", Some(worst(model.apps.iter().map(|a| a.level), Level::Idle))),
        ("/platform", Active::Platform, "Platform", Some(model.platform.level)),
        ("/docs", Active::Docs, "Docs", None),
    ];
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="light dark";
                meta name="robots" content="noindex, nofollow";
                @if let Some(seconds) = refresh { meta http-equiv="refresh" content=(seconds); }
                title { (title) " · Inventory" }
                link rel="icon" href="/static/favicon.svg" type="image/svg+xml";
                link rel="stylesheet" href=(format!("/static/style.css?v={}", ctx.style_version));
            }
            body class=(format!("level-{}", model.level.as_str())) {
                a.skip href="#main" { "Skip to content" }
                header.masthead {
                    a.brand href="/" {
                        span.brand-mark aria-hidden="true" {}
                        span.brand-name { "inventory" }
                        span.brand-host { (ctx.cluster_name) }
                    }
                    nav.nav aria-label="Sections" {
                        @for (href, id, label, level) in nav {
                            a href=(href) aria-current=[(id == active).then_some("page")] { @if let Some(l) = level { (dot(l)) } (label) }
                        }
                    }
                    div.who {
                        span.snapshot title=(format!("Live data read from the cluster at {}", utc(model.taken_at))) { "live · " (when(Some(model.taken_at), ctx.now, "—")) }
                        @if let Some(user) = ctx.user { span.user { (user) } }
                    }
                }
                @if !model.errors.is_empty() {
                    div.banner.banner-unknown role="status" {
                        strong { "Some live data is missing." }
                        " Could not read "
                        @for (i, (resource, error)) in model.errors.iter().enumerate() {
                            @if i > 0 { ", " }
                            code { (resource.name()) } " (" (error) ")"
                        }
                        ". What depends on it shows as unknown."
                    }
                }
                main #main { (body) }
                footer.footer {
                    span { "Read-only. Live data from the Kubernetes API, details from " code { "inventory.md" } "." }
                    span { "inventory-ui " code { (ctx.version) } " · " code { (short(ctx.commit)) } }
                }
            }
        }
    }
    .into_string()
}

fn problem_list(class: &str, problems: &[String], limit: usize) -> Markup {
    html! {
        @if !problems.is_empty() {
            ul class=(class) {
                @for p in problems.iter().take(limit) { li { (p) } }
                @if problems.len() > limit { li.muted { "+" (problems.len() - limit) " more" } }
            }
        }
    }
}

// ---------------------------------------------------------------- home

fn env_lane(app: &AppView, env: EnvName, ctx: &PageContext) -> Markup {
    let Some(view) = app.envs.get(env) else {
        return html! { div.lane.lane-absent { span class=(format!("env env-{}", env.as_str())) { (env.label()) } span.muted { "not on this cluster" } } };
    };
    let ready = view.workloads.iter().filter(|w| w.status.level == Level::Ok).count();
    // The oldest of the databases' last good backups: the one to worry about
    let last_backup = view.databases.iter().filter_map(|d| d.last_good_backup.as_ref().and_then(|b| b.stopped_at)).min();
    let cert_days = view.certificates.iter().filter_map(|c| c.days_left).min();
    html! {
        div.lane {
            div.lane-head { span class=(format!("env env-{}", env.as_str())) { (env.label()) } (dot(view.level)) }
            dl.lane-facts {
                div { dt { "workloads" } dd { @if view.workloads.is_empty() { "—" } @else { (ready) "/" (view.workloads.len()) " ok" } } }
                div { dt { "Flux" } dd { @if let Some(f) = &view.flux { (revision(f.revision.as_ref(), false)) } @else { span.muted { "none" } } } }
                @if !view.databases.is_empty() { div { dt { "backup" } dd { (when(last_backup, ctx.now, "none yet")) } } }
                @if !view.cronjobs.is_empty() { div { dt { "jobs" } dd { (jobs_summary(view)) } } }
                @if let Some(days) = cert_days { div { dt { "TLS" } dd { (days) " d" } } }
            }
            (problem_list("lane-problems", &view.problems, 4))
        }
    }
}

/// "2/2 ok", or "1 not run yet" for jobs whose first slot has not come
fn jobs_summary(view: &EnvView) -> Markup {
    let idle = view.cronjobs.iter().filter(|j| j.status.level == Level::Idle).count();
    let judged = view.cronjobs.len() - idle;
    let ok = view.cronjobs.iter().filter(|j| j.status.level == Level::Ok).count();
    html! {
        @if judged > 0 { (ok) "/" (judged) " ok" }
        @if judged > 0 && idle > 0 { " · " }
        @if idle > 0 { span.muted { (idle) " not run yet" } }
    }
}

fn app_card(app: &AppView, ctx: &PageContext) -> Markup {
    let mut hosts: Vec<&str> = Vec::new();
    for env in EnvName::ALL {
        for h in app.envs.get(env).map(|e| e.hosts.as_slice()).unwrap_or(&[]) {
            if !hosts.contains(&h.host.as_str()) {
                hosts.push(&h.host);
            }
        }
    }
    html! {
        article class=(format!("card card-{}", app.level.as_str())) {
            div.card-body {
                header.card-head {
                    h3 { a.card-link href=(format!("/apps/{}", app.id)) { (app.name) } }
                    span.card-level { (app.level.label()) }
                }
                @if let Some(q) = app.section.and_then(|s| s.qualifier.as_deref()) { p.card-sub { (q) } }
                div.lanes { @for env in EnvName::ALL { (env_lane(app, env, ctx)) } }
                @if !hosts.is_empty() { p.card-hosts { @for h in &hosts { code { (h) } } } }
            }
        }
    }
}

fn platform_card(ctx: &PageContext) -> Markup {
    let p = &ctx.model.platform;
    let flux_ok = p.flux.iter().filter(|f| f.status.level == Level::Ok).count();
    let workloads: Vec<&WorkloadView> = p.namespaces.iter().flat_map(|g| g.workloads.iter()).collect();
    let w_ok = workloads.iter().filter(|w| w.status.level == Level::Ok).count();
    let soonest = p.certificates.iter().filter_map(|c| c.days_left).min();
    html! {
        article class=(format!("card card-{} card-platform", p.level.as_str())) {
            div.card-body {
                header.card-head { h3 { a.card-link href="/platform" { "Platform" } } span.card-level { (p.level.label()) } }
                p.card-sub { "Node, Flux, controllers and monitoring" }
                dl.stats {
                    div { dt { "node" } dd { @if let Some(n) = p.nodes.first() { (dot(n.status.level)) (n.name) } @else { span.muted { "—" } } } }
                    div { dt { "Flux" } dd { (flux_ok) "/" (p.flux.len()) " ready" } }
                    div { dt { "workloads" } dd { (w_ok) "/" (workloads.len()) " ok" } }
                    div { dt { "certificates" } dd { @if let Some(d) = soonest { (d) " d min" } @else { "—" } } }
                }
                (problem_list("lane-problems", &p.problems, 5))
            }
        }
    }
}

fn summary_line(model: &Model) -> Markup {
    if matches!(model.level, Level::Ok | Level::Idle) {
        return html! { span.headline-ok { "Everything checks out." } };
    }
    let levels: Vec<Level> = model.apps.iter().map(|a| a.level).chain([model.platform.level]).collect();
    let count = |l: Level| levels.iter().filter(|x| **x == l).count();
    let mut parts = Vec::new();
    let (bad, warn, unknown) = (count(Level::Bad), count(Level::Warn), count(Level::Unknown));
    if bad > 0 {
        parts.push(format!("{bad} broken"));
    }
    if warn > 0 {
        parts.push(format!("{warn} need{} a look", if warn == 1 { "s" } else { "" }));
    }
    if unknown > 0 {
        parts.push(format!("{unknown} unknown"));
    }
    html! { span { (parts.join(" · ")) } }
}

pub fn home(ctx: &PageContext) -> String {
    let model = ctx.model;
    let open_items: usize =
        model.docs.iter().map(|d| d.open_items).sum::<usize>() + model.apps.iter().filter_map(|a| a.section).map(|s| s.open_items).sum::<usize>();
    let body = html! {
        section.hero {
            div class=(format!("hero-signal signal-{}", model.level.as_str())) aria-hidden="true" { span {} span {} span {} }
            div {
                p.eyebrow { (ctx.cluster_name) " · " (plural(model.apps.len(), "application")) }
                h1.headline { (summary_line(model)) }
                p.hero-meta {
                    "Live state " (when(Some(model.taken_at), ctx.now, "—"))
                    @if open_items > 0 { " · " a href="/docs" { (plural(open_items, "open item")) } " in " code { "inventory.md" } }
                    ". The page reloads every minute."
                }
            }
        }
        section aria-labelledby="apps-h" {
            h2 #apps-h .section-h { "Applications" }
            div.grid { @for a in &model.apps { (app_card(a, ctx)) } (platform_card(ctx)) }
        }
        section aria-labelledby="docs-h" {
            h2 #docs-h .section-h { "From " code { "inventory.md" } }
            ul.doc-list {
                @for d in &model.docs {
                    li { a href=(format!("/docs/{}", d.slug)) {
                        span.doc-title { (d.title) }
                        @if d.open_items > 0 { span.pill.pill-warn { (plural(d.open_items, "open item")) } }
                    } }
                }
            }
        }
    };
    layout(ctx, "Overview", Active::Home, Some(60), body)
}

// ---------------------------------------------------------------- application page

fn block(title: &str, content: Markup, aside: Option<Markup>) -> Markup {
    html! {
        section.block {
            h3.block-h { (title) @if let Some(a) = aside { span.block-aside { (a) } } }
            (content)
        }
    }
}

fn flux_block(flux: Option<&FluxView>, ctx: &PageContext) -> Markup {
    let Some(flux) = flux else {
        let missing = Check { level: Level::Bad, text: "no Flux Kustomization for this namespace".into(), detail: None };
        return block("Flux", html! { p.empty { (check(&missing, true)) } }, None);
    };
    block(
        "Flux",
        html! {
            dl.kv {
                div { dt { "status" } dd { (check(&flux.status, true)) } }
                div { dt { "revision" } dd { (revision(flux.revision.as_ref(), true)) } }
                div { dt { "since" } dd { (when(flux.since, ctx.now, "—")) } }
                div { dt { "path" } dd { code { (flux.path.as_deref().unwrap_or("—")) } } }
            }
        },
        Some(html! { code { (flux.name) } }),
    )
}

fn hosts_block(hosts: &[HostView]) -> Markup {
    if hosts.is_empty() {
        return block("Hosts", html! { p.empty.muted { "No Ingress in this namespace." } }, None);
    }
    block(
        "Hosts",
        html! {
            ul.hosts {
                @for h in hosts {
                    li {
                        a.host href=(format!("https://{}/", h.host)) target="_blank" rel="noopener noreferrer" { (h.host) }
                        span.host-paths { @for p in &h.paths { code { (p) } } }
                        @if let Some(c) = &h.certificate {
                            span.host-cert {
                                (check(&c.status, false))
                                span.muted { "until " @if let Some(t) = c.not_after { time datetime=(iso(t)) { (t.format("%Y-%m-%d")) } } @else { "—" } }
                            }
                        } @else {
                            span.muted.host-cert { "no certificate here" }
                        }
                    }
                }
            }
        },
        None,
    )
}

fn container_row(c: &ContainerView) -> Markup {
    html! {
        div.image {
            span.image-name { (c.name) }
            code.image-repo { (c.repository) @if let Some(tag) = &c.tag { span.muted { ":" (tag) } } }
            span.image-digest {
                @if let Some(d) = &c.digest { code title=(d) { (short_digest(d)) } }
                @else { span.pill title="The manifest pins a tag, not a digest" { "tag only" } }
                @if c.drift {
                    span.pill.pill-warn { "running " (c.running.iter().map(|r| short_digest(&r.digest)).collect::<Vec<_>>().join(", ")) }
                } @else if !c.running.is_empty() {
                    span.muted title="Every pod runs the pinned digest" { "running" }
                }
            }
        }
    }
}

fn pod_rows(pods: &[PodView], ctx: &PageContext) -> Markup {
    if pods.is_empty() {
        return html! {};
    }
    html! {
        table.pods {
            thead { tr { th scope="col" { "pod" } th scope="col" { "state" } th scope="col" { "ready" } th scope="col" { "restarts" } th scope="col" { "started" } } }
            tbody {
                @for p in pods {
                    tr {
                        td { code { (p.name) } }
                        td { (check(&p.status, false)) }
                        td.num { (p.ready) }
                        td.num {
                            @if p.restarts > 0 {
                                @let title = p.last_restart.as_ref().map(|r| format!("last: {}{}", r.reason, r.at.map(|t| format!(" at {}", utc(t))).unwrap_or_default())).unwrap_or_default();
                                span title=(title) {
                                    (p.restarts)
                                    @if let Some(at) = p.last_restart.as_ref().and_then(|r| r.at) { " " span.muted { "(" (relative(at, ctx.now)) ")" } }
                                }
                            } @else { "0" }
                        }
                        td { (when(p.started_at, ctx.now, "—")) }
                    }
                }
            }
        }
    }
}

fn workloads_block(workloads: &[WorkloadView], other_pods: &[PodView], ctx: &PageContext) -> Markup {
    if workloads.is_empty() && other_pods.is_empty() {
        return block("Workloads", html! { p.empty.muted { "None." } }, None);
    }
    block(
        "Workloads",
        html! {
            @for w in workloads {
                div.workload {
                    div.workload-head {
                        span.workload-name { span.kind { @if w.kind == WorkloadKind::Deployment { "deploy" } @else { "sts" } } (w.name) }
                        (check(&w.status, true))
                    }
                    @for c in &w.containers { (container_row(c)) }
                    (pod_rows(&w.pods, ctx))
                }
            }
            @if !other_pods.is_empty() {
                div.workload { div.workload-head { span.workload-name { "other pods" } } (pod_rows(other_pods, ctx)) }
            }
        },
        None,
    )
}

fn backup_line(b: Option<&BackupView>, ctx: &PageContext) -> Markup {
    let Some(b) = b else { return html! { span.muted { "none" } } };
    let duration = match (b.started_at, b.stopped_at) {
        (Some(s), Some(e)) => Some(((e - s).num_milliseconds() as f64 / 1000.0).round().max(0.0) as i64),
        _ => None,
    };
    html! {
        (when(b.stopped_at.or(b.started_at), ctx.now, "—"))
        " "
        span.muted { "· " (b.phase) @if let Some(d) = duration { " in " (d) "s" } @if !b.scheduled { " · on demand" } }
    }
}

fn databases_block(dbs: &[DatabaseView], ctx: &PageContext) -> Markup {
    if dbs.is_empty() {
        return html! {};
    }
    block(
        "Databases",
        html! {
            @for d in dbs {
                div.db {
                    div.workload-head { span.workload-name { span.kind { "pg" } (d.name) } (check(&d.status, false)) }
                    dl.kv {
                        div { dt { "instances" } dd { (d.ready_instances) "/" (d.instances) " ready" @if let Some(p) = &d.primary { " " span.muted { "· primary " code { (p) } } } } }
                        div { dt { "postgres" } dd { code { (d.postgres.as_deref().unwrap_or("—")) } } }
                        div { dt { "WAL" } dd { (check(&d.archiving, true)) } }
                        div { dt { "backups" } dd { (check(&d.backups, true)) } }
                        div { dt { "last good" } dd { (backup_line(d.last_good_backup.as_ref(), ctx)) } }
                        @if let Some(latest) = d.latest_backup.as_ref().filter(|l| d.last_good_backup.as_ref().is_none_or(|g| g.name != l.name)) {
                            div { dt { "latest" } dd { (backup_line(Some(latest), ctx)) @if let Some(e) = &latest.error { " " span.check-detail { (e) } } } }
                        }
                        @if let Some(s) = &d.schedule {
                            div { dt { "next" } dd { (when(s.next, ctx.now, "—")) " " span.muted { "· " code { (s.spec.as_deref().unwrap_or("")) } } } }
                        }
                    }
                }
            }
        },
        None,
    )
}

fn cron_block(jobs: &[CronJobView], qualified: bool, ctx: &PageContext) -> Markup {
    if jobs.is_empty() {
        return html! {};
    }
    block(
        "Scheduled jobs",
        html! {
            table.jobs {
                thead { tr { th scope="col" { "job" } th scope="col" { "state" } th scope="col" { "last success" } th scope="col" { "next" } } }
                tbody {
                    @for j in jobs {
                        tr {
                            td { code { @if qualified { (j.namespace) "/" } (j.name) } span.sched { code { (j.schedule) } " UTC" } }
                            td { (check(&j.status, true)) }
                            td { (when(j.last_success, ctx.now, "never")) }
                            td { (when(j.next, ctx.now, "—")) }
                        }
                    }
                }
            }
        },
        None,
    )
}

fn certs_block(certs: &[CertView], hosts: &[HostView], ctx: &PageContext) -> Markup {
    // Certificates already shown next to their host are not repeated
    let rest: Vec<&CertView> = certs.iter().filter(|c| !hosts.iter().any(|h| h.certificate.as_ref().is_some_and(|hc| hc.same(c)))).collect();
    if rest.is_empty() {
        return html! {};
    }
    block(
        "Other certificates",
        html! {
            ul.certs {
                @for c in rest {
                    li { code { (c.name) } " " (check(&c.status, true)) " " span.muted { (c.dns_names.join(", ")) " · until " (when(c.not_after, ctx.now, "—")) } }
                }
            }
        },
        None,
    )
}

fn env_column(app: &AppView, env: EnvName, ctx: &PageContext) -> Markup {
    let Some(view) = app.envs.get(env) else {
        return html! {
            section.env-col.env-col-absent aria-label=(env.label()) {
                header.env-col-head { span class=(format!("env env-{}", env.as_str())) { (env.label()) } }
                p.absent { "No " code { (app.id) "-" (env.as_str()) } " namespace on " (ctx.cluster_name) "." @if app.section.is_some() { " See the details below." } }
            }
        };
    };
    html! {
        section class=(format!("env-col env-col-{}", view.level.as_str())) aria-label=(env.label()) {
            header.env-col-head {
                span class=(format!("env env-{}", env.as_str())) { (env.label()) }
                span.env-ns { code { (view.namespace) } }
                span.env-level { (dot(view.level)) (view.level.label()) }
            }
            @if !view.problems.is_empty() { ul.problems { @for p in &view.problems { li { (p) } } } }
            (flux_block(view.flux.as_ref(), ctx))
            (hosts_block(&view.hosts))
            (workloads_block(&view.workloads, &view.other_pods, ctx))
            (databases_block(&view.databases, ctx))
            (cron_block(&view.cronjobs, false, ctx))
            (certs_block(&view.certificates, &view.hosts, ctx))
        }
    }
}

fn toc(section: &Section) -> Markup {
    let heads = headings_of(&section.body);
    if heads.len() < 2 {
        return html! {};
    }
    html! { nav.toc aria-label="On this page" { ul { @for h in &heads { li class=(format!("toc-{}", h.level)) { a href=(format!("#{}", h.id)) { (h.text) } } } } } }
}

pub fn app(ctx: &PageContext, app: &AppView) -> String {
    let body = html! {
        section.page-head {
            p.eyebrow { a href="/" { "Overview" } " / application" }
            h1 { (dot(app.level)) (app.name) }
            @if let Some(q) = app.section.and_then(|s| s.qualifier.as_deref()) { p.page-sub { (q) } }
        }
        div.env-grid { @for env in EnvName::ALL { (env_column(app, env, ctx)) } }
        @if let Some(section) = app.section {
            section.doc.doc-app aria-labelledby="doc-h" {
                h2 #doc-h .section-h {
                    "Details from " code { "inventory.md" }
                    @if section.open_items > 0 { " " span.pill.pill-warn { (plural(section.open_items, "open item")) } }
                }
                (toc(section))
                div.prose { (PreEscaped(&section.html)) }
            }
        } @else {
            p.empty.muted { "No section in " code { "inventory.md" } " carries " code { "<!-- app: " (app.id) " -->" } "." }
        }
    };
    layout(ctx, &app.name, Active::Home, None, body)
}

// ---------------------------------------------------------------- platform page

fn node_block(n: &NodeView, ctx: &PageContext) -> Markup {
    html! {
        div.node {
            div.workload-head { span.workload-name { span.kind { "node" } (n.name) } (check(&n.status, true)) }
            dl.kv.kv-wide {
                div { dt { "Kubernetes" } dd { code { (n.kubelet.as_deref().unwrap_or("—")) } } }
                div { dt { "runtime" } dd { code { (n.runtime.as_deref().unwrap_or("—")) } } }
                div { dt { "OS" } dd { (n.os.as_deref().unwrap_or("—")) " " span.muted { "· kernel " code { (n.kernel.as_deref().unwrap_or("—")) } " · " (n.arch.as_deref().unwrap_or("")) } } }
                div { dt { "capacity" } dd { (n.cpu.as_deref().unwrap_or("—")) " CPU · " @if let Some(m) = n.memory_gib { (m) } @else { "—" } " GiB" } }
                div { dt { "pods" } dd { (n.pods) @if let Some(c) = n.pod_capacity { " " span.muted { "/ " (c) } } } }
                div { dt { "joined" } dd { (when(n.created_at, ctx.now, "—")) } }
            }
        }
    }
}

pub fn platform(ctx: &PageContext) -> String {
    let p = &ctx.model.platform;
    let body = html! {
        section.page-head {
            p.eyebrow { a href="/" { "Overview" } " / platform" }
            h1 { (dot(p.level)) "Platform" }
            p.page-sub { "What every application runs on. Namespaces without " code { "-staging" } " or " code { "-production" } "." }
        }
        @if !p.problems.is_empty() { ul.problems.problems-wide { @for x in &p.problems { li { (x) } } } }
        div.platform-grid {
            (block("Nodes", html! {
                @if p.nodes.is_empty() { p.empty.muted { "No node data." } }
                @for n in &p.nodes { (node_block(n, ctx)) }
            }, None))
            (block("Flux", html! {
                table.jobs {
                    thead { tr { th scope="col" { "Kustomization" } th scope="col" { "state" } th scope="col" { "revision" } th scope="col" { "since" } } }
                    tbody { @for f in &p.flux { tr {
                        td { code { (f.name) } span.sched { code { (f.path.as_deref().unwrap_or("")) } } }
                        td { (check(&f.status, true)) }
                        td { (revision(f.revision.as_ref(), true)) }
                        td { (when(f.since, ctx.now, "—")) }
                    } } }
                }
                table.jobs {
                    thead { tr { th scope="col" { "source" } th scope="col" { "state" } th scope="col" { "revision" } } }
                    tbody { @for s in &p.sources { tr {
                        td { code { (s.name) } span.sched { code { (s.url.as_deref().unwrap_or("")) } } }
                        td { (check(&s.status, true)) }
                        td { (revision(s.revision.as_ref(), true)) }
                    } } }
                }
            }, None))
            (block("Hosts", html! {
                @if p.hosts.is_empty() { p.empty.muted { "None." } } @else {
                    ul.hosts { @for h in &p.hosts { li {
                        a.host href=(format!("https://{}/", h.host)) target="_blank" rel="noopener noreferrer" { (h.host) }
                        span.host-paths { @for x in &h.paths { code { (x) } } }
                        @if let Some(c) = &h.certificate { span.host-cert { (check(&c.status, false)) } }
                    } } }
                }
            }, None))
            (block("Certificates", html! {
                table.jobs {
                    thead { tr { th scope="col" { "certificate" } th scope="col" { "state" } th scope="col" { "issuer" } th scope="col" { "expires" } } }
                    tbody { @for c in &p.certificates { tr {
                        td { code { (c.namespace) "/" (c.name) } span.sched { (c.dns_names.join(", ")) } }
                        td { (check(&c.status, true)) }
                        td { code { (c.issuer.as_deref().unwrap_or("—")) } }
                        td { (when(c.not_after, ctx.now, "—")) }
                    } } }
                }
            }, None))
            (cron_block(&p.cronjobs, true, ctx))
        }
        h2.section-h { "Namespaces" }
        div.ns-grid {
            @for g in &p.namespaces {
                section class=(format!("env-col env-col-{}", g.level.as_str())) aria-label=(g.namespace) {
                    header.env-col-head { span.env-ns { code { (g.namespace) } } span.env-level { (dot(g.level)) (g.level.label()) } }
                    (workloads_block(&g.workloads, &g.other_pods, ctx))
                }
            }
        }
    };
    layout(ctx, "Platform", Active::Platform, None, body)
}

// ---------------------------------------------------------------- docs

pub fn doc_index(ctx: &PageContext) -> String {
    let inv = ctx.inventory;
    let body = html! {
        section.page-head { p.eyebrow { a href="/" { "Overview" } " / docs" } h1 { (inv.title) } }
        div.prose.intro { (PreEscaped(&inv.intro_html)) }
        ul.doc-list.doc-list-wide {
            @for s in &inv.sections {
                @let href = match &s.app_id { Some(id) => format!("/apps/{id}"), None => format!("/docs/{}", s.slug) };
                li { a href=(href) {
                    span.doc-title { (s.title) }
                    @if s.app_id.is_some() { span.pill { "application" } }
                    @if s.open_items > 0 { span.pill.pill-warn { (plural(s.open_items, "open item")) } }
                } }
            }
        }
    };
    layout(ctx, "Docs", Active::Docs, None, body)
}

pub fn doc(ctx: &PageContext, section: &Section) -> String {
    let body = html! {
        section.page-head { p.eyebrow { a href="/" { "Overview" } " / " a href="/docs" { "docs" } } h1 { (section.title) } }
        div.doc { (toc(section)) div.prose { (PreEscaped(&section.html)) } }
    };
    layout(ctx, &section.title, Active::Docs, None, body)
}

pub fn not_found(ctx: &PageContext) -> String {
    let body = html! { section.page-head { p.eyebrow { "404" } h1 { "Nothing here" } p.page-sub { a href="/" { "Back to the overview" } } } };
    layout(ctx, "Not found", Active::None, None, body)
}

/// When even the model cannot be built: no live data, no layout
pub fn failure(message: &str) -> String {
    html! {
        (DOCTYPE)
        html lang="en" {
            head { meta charset="utf-8"; meta name="viewport" content="width=device-width, initial-scale=1"; title { "Error · Inventory" } link rel="stylesheet" href="/static/style.css"; }
            body { main #main .failure { p.eyebrow { "500" } h1 { "Could not build this page" } p { (message) } } }
        }
    }
    .into_string()
}
