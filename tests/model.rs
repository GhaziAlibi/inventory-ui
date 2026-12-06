mod common;

use common::{assign, at, condition, find, load_inventory, load_snapshot, now};
use inventory_ui::inventory::Inventory;
use inventory_ui::kube::{Resource, Snapshot};
use inventory_ui::model::{AppView, EnvName, EnvView, ImageRef, Level, Model, Revision, build, github_commit_url, parse_revision, split_image, worst};
use inventory_ui::time::{Time, iso};
use serde_json::{Value, json};

fn model_at<'a>(inv: &'a Inventory, change: impl FnOnce(&mut Snapshot), at: Time) -> Model<'a> {
    let mut s = load_snapshot();
    change(&mut s);
    build(&s, inv, at)
}

fn model(inv: &Inventory) -> Model<'_> {
    model_at(inv, |_| {}, now())
}

fn app<'m, 'a>(m: &'m Model<'a>, id: &str) -> &'m AppView<'a> {
    m.apps.iter().find(|a| a.id == id).unwrap_or_else(|| panic!("app {id}"))
}

fn env<'m>(m: &'m Model, id: &str, e: EnvName) -> &'m EnvView {
    app(m, id).envs.get(e).unwrap_or_else(|| panic!("{id} {e:?}"))
}

use EnvName::{Production, Staging};

// ---------------------------------------------------------------- the cluster as it was

#[test]
fn finds_the_applications_in_inventory_order_with_the_right_environments() {
    let inv = load_inventory();
    let m = model(&inv);
    let apps: Vec<(&str, &str, Vec<&str>)> = m.apps.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.envs.iter().map(|e| e.env.as_str()).collect())).collect();
    assert_eq!(
        apps,
        [
            ("shop", "Shop", vec!["staging", "production"]),
            ("blog", "Blog", vec!["production"]),
            ("market", "Market", vec!["staging"]),
            ("keeper", "Keeper", vec!["staging"]),
            // In inventory.md, not yet on the cluster when the fixtures were taken
            ("inventory", "Inventory UI", vec![]),
        ]
    );
}

#[test]
fn everything_was_healthy() {
    let inv = load_inventory();
    let m = model(&inv);
    assert_eq!(m.level, Level::Ok);
    for a in m.apps.iter().filter(|a| !a.envs.is_empty()) {
        let problems: Vec<&String> = a.envs.iter().flat_map(|e| &e.problems).collect();
        assert_eq!(a.level, Level::Ok, "{}: {problems:?}", a.id);
    }
    assert_eq!(m.platform.level, Level::Ok, "{:?}", m.platform.problems);
}

#[test]
fn reads_flux_status_and_links_the_revision_to_github() {
    let inv = load_inventory();
    let m = model(&inv);
    let flux = env(&m, "shop", Production).flux.as_ref().unwrap();
    assert_eq!(flux.status.level, Level::Ok);
    assert_eq!(flux.path.as_deref(), Some("./applications/shop/production"));
    assert_eq!(
        flux.revision,
        Some(Revision {
            r#ref: "main".into(),
            sha: "b3f4db675344b564da4630451b72892d72e04fce".into(),
            url: Some("https://github.com/example/cluster-config/commit/b3f4db675344b564da4630451b72892d72e04fce".into()),
        })
    );
}

#[test]
fn shows_the_pinned_digests_and_the_digests_the_pods_run() {
    let inv = load_inventory();
    let m = model(&inv);
    let prod = env(&m, "shop", Production);
    let app = prod.workloads.iter().find(|w| w.name == "app").unwrap();
    assert_eq!(app.status.text, "1/1 ready");
    let c = &app.containers[0];
    assert_eq!(app.containers.len(), 1);
    assert_eq!((c.name.as_str(), c.repository.as_str(), c.tag.as_deref()), ("app", "ghcr.io/example/shop-app", None));
    let digest = "sha256:d42bc5703b6a0429ebc34ce201f7ae23c8ff50450a81d1f79da58ad95bb9d890";
    assert_eq!(c.digest.as_deref(), Some(digest));
    assert_eq!(c.running.iter().map(|r| (r.digest.as_str(), r.pods)).collect::<Vec<_>>(), [(digest, 1)]);
    assert!(!c.drift);
    // runner pods report the image under its old repository name; only the digest is compared
    assert!(!prod.workloads.iter().find(|w| w.name == "runner").unwrap().containers[0].drift);
}

#[test]
fn groups_hosts_with_their_paths_and_certificate() {
    let inv = load_inventory();
    let m = model(&inv);
    let hosts: Vec<(&str, Vec<&str>, Option<&str>)> = env(&m, "shop", Production)
        .hosts
        .iter()
        .map(|h| (h.host.as_str(), h.paths.iter().map(String::as_str).collect(), h.certificate.as_ref().map(|c| c.name.as_str())))
        .collect();
    assert_eq!(
        hosts,
        [("shop.example.com", vec!["/", "/api/auth/", "/ops/", "/metrics"], Some("app-tls")), ("www.shop.example.com", vec!["/"], Some("app-tls"))]
    );
    assert_eq!(env(&m, "keeper", Staging).hosts[0].host, "api-staging.keeper.example.com");
}

#[test]
fn reads_databases_wal_archiving_and_backups() {
    let inv = load_inventory();
    let m = model(&inv);
    let db = &env(&m, "shop", Production).databases[0];
    assert_eq!(db.name, "shop-db");
    assert_eq!(db.postgres.as_deref(), Some("18.7-system-trixie"));
    assert_eq!(db.archiving.level, Level::Ok);
    assert_eq!(db.backups.level, Level::Ok);
    assert_eq!(db.last_good_backup.as_ref().unwrap().name, "nightly-20261205030000");
    assert_eq!(db.schedule.as_ref().unwrap().next.map(iso).as_deref(), Some("2026-12-06T03:00:00.000Z"));
}

#[test]
fn a_restore_test_database_without_backups_is_shown_not_counted_as_broken() {
    let inv = load_inventory();
    let m = model(&inv);
    let pitr = env(&m, "shop", Staging).databases.iter().find(|d| d.name == "shop-db-pitr").unwrap();
    assert_eq!(pitr.backups.level, Level::Idle);
    assert_eq!(pitr.backups.text, "no backups configured");
    assert_eq!(pitr.status.level, Level::Ok);
}

#[test]
fn a_cronjob_that_has_not_had_its_first_slot_yet_is_idle_with_its_next_run() {
    let inv = load_inventory();
    let m = model(&inv);
    let keys = env(&m, "keeper", Staging).cronjobs.iter().find(|j| j.name == "keys-backup").unwrap();
    assert_eq!(keys.status.level, Level::Idle);
    assert_eq!(keys.status.text, "not run yet");
    assert_eq!(keys.next.map(iso).as_deref(), Some("2026-12-06T03:30:00.000Z"));
}

#[test]
fn old_restarts_are_counted_but_do_not_raise_a_warning() {
    let inv = load_inventory();
    let m = model(&inv);
    let blog = env(&m, "blog", Production).workloads.iter().find(|w| w.name == "blog").unwrap();
    assert_eq!(blog.pods[0].restarts, 6);
    assert_eq!(blog.pods[0].last_restart.as_ref().unwrap().reason, "Error");
    assert_eq!(blog.status.level, Level::Ok);
}

#[test]
fn puts_the_rest_on_the_platform_view() {
    let inv = load_inventory();
    let m = model(&inv);
    let p = &m.platform;
    assert_eq!(p.nodes[0].name, "demo-1");
    assert_eq!(p.nodes[0].memory_gib, Some(62.7));
    assert_eq!(
        p.flux.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["flux-system", "keeper-operator", "platform", "platform-configs", "platform-secrets", "sandbox"]
    );
    assert_eq!(p.hosts.iter().map(|h| h.host.as_str()).collect::<Vec<_>>(), ["monitor.example.com", "telemetry.example.com"]);
    assert!(p.namespaces.iter().any(|g| g.namespace == "monitoring"));
    assert!(!p.namespaces.iter().any(|g| g.namespace.ends_with("-staging") || g.namespace.ends_with("-production")));
    assert_eq!(
        p.sources.iter().find(|s| s.name == "keeper-operator").and_then(|s| s.revision.as_ref()).and_then(|r| r.url.as_deref()),
        Some("https://github.com/example/keeper-operator/commit/9d8a43c22b08556eed5feefbd822651b57623592")
    );
}

// ---------------------------------------------------------------- when something is wrong

fn first_pod_named<'a>(s: &'a mut Snapshot, prefix: &str) -> &'a mut Value {
    s.items.get_mut(&Resource::Pods).unwrap().iter_mut().find(|p| p["metadata"]["name"].as_str().unwrap().starts_with(prefix)).unwrap()
}

#[test]
fn a_failing_flux_kustomization_breaks_its_environment() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            let ks = find(s, Resource::Kustomizations, "flux-system", "shop-staging");
            assign(condition(ks, "Ready"), json!({ "status": "False", "reason": "BuildFailed", "message": "kustomize build failed" }));
        },
        now(),
    );
    let e = env(&m, "shop", Staging);
    assert_eq!(e.level, Level::Bad);
    assert_eq!(e.problems, ["Flux: BuildFailed"]);
    assert_eq!(app(&m, "shop").level, Level::Bad);
    assert_eq!(env(&m, "shop", Production).level, Level::Ok);
}

#[test]
fn an_environment_without_a_kustomization_is_broken() {
    let inv = load_inventory();
    let m = model_at(&inv, |s| s.items.get_mut(&Resource::Kustomizations).unwrap().retain(|k| k["metadata"]["name"] != "keeper-staging"), now());
    assert_eq!(env(&m, "keeper", Staging).level, Level::Bad);
    assert!(env(&m, "keeper", Staging).problems.contains(&"Flux: no Kustomization".to_owned()));
}

#[test]
fn a_pod_in_crashloopbackoff_breaks_its_workload() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            let pod = first_pod_named(s, "server-");
            assign(&mut pod["status"]["containerStatuses"][0], json!({ "ready": false, "state": { "waiting": { "reason": "CrashLoopBackOff" } } }));
            assign(&mut find(s, Resource::Deployments, "keeper-staging", "server")["status"], json!({ "readyReplicas": 0 }));
        },
        now(),
    );
    let server = env(&m, "keeper", Staging).workloads.iter().find(|w| w.name == "server").unwrap();
    assert_eq!(server.status.level, Level::Bad);
    assert_eq!(server.pods[0].status.text, "CrashLoopBackOff");
}

#[test]
fn a_pod_running_another_digest_than_the_manifest_pins_is_drift() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            let d = find(s, Resource::Deployments, "market-staging", "app");
            d["spec"]["template"]["spec"]["containers"][0]["image"] = json!(format!("ghcr.io/example/market-app@sha256:{}", "1".repeat(64)));
        },
        now(),
    );
    let w = &env(&m, "market", Staging).workloads[0];
    assert!(w.containers[0].drift);
    assert_eq!(w.status.level, Level::Warn);
    assert_eq!(w.status.text, "image drift");
}

#[test]
fn a_recent_restart_is_worth_a_look() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| first_pod_named(s, "blog-6")["status"]["containerStatuses"][0]["lastState"]["terminated"]["finishedAt"] = json!("2026-12-05T21:00:00Z"),
        now(),
    );
    let blog = env(&m, "blog", Production).workloads.iter().find(|w| w.name == "blog").unwrap();
    assert_eq!(blog.status.level, Level::Warn);
    assert_eq!(blog.pods[0].status.text, "restarted recently");
}

#[test]
fn a_failed_base_backup_breaks_the_database() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            assign(
                &mut find(s, Resource::Backups, "keeper-staging", "nightly-20261205140410")["status"],
                json!({ "phase": "failed", "error": "can not reach the bucket" }),
            )
        },
        now(),
    );
    let db = &env(&m, "keeper", Staging).databases[0];
    assert_eq!(db.backups.level, Level::Bad);
    assert_eq!(db.backups.detail.as_deref(), Some("can not reach the bucket"));
    assert_eq!(db.status.level, Level::Bad);
}

#[test]
fn a_scheduled_backup_that_never_came_is_overdue() {
    let inv = load_inventory();
    let m = model_at(&inv, |_| {}, at("2026-12-06T05:00:00Z"));
    let db = &env(&m, "shop", Production).databases[0];
    assert_eq!(db.backups.level, Level::Warn);
    assert_eq!(db.backups.text, "scheduled run overdue");
}

#[test]
fn wal_archiving_failing_breaks_the_database() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            assign(
                condition(find(s, Resource::Clusters, "market-staging", "market-db"), "ContinuousArchiving"),
                json!({ "status": "False", "message": "unexpected failure invoking barman-cloud-wal-archive" }),
            )
        },
        now(),
    );
    assert_eq!(env(&m, "market", Staging).databases[0].archiving.level, Level::Bad);
    assert!(env(&m, "market", Staging).problems.contains(&"market-db WAL: WAL archiving failing".to_owned()));
}

#[test]
fn a_cronjob_whose_last_run_failed_is_broken_one_that_missed_its_slot_needs_a_look() {
    let inv = load_inventory();
    let failed = model_at(
        &inv,
        |s| {
            assign(
                &mut find(s, Resource::Cronjobs, "blog-production", "database-backup")["status"],
                json!({ "lastScheduleTime": "2026-12-05T18:15:00Z", "lastSuccessfulTime": "2026-12-05T12:15:19Z" }),
            )
        },
        now(),
    );
    assert_eq!(env(&failed, "blog", Production).cronjobs.iter().find(|j| j.name == "database-backup").unwrap().status.level, Level::Bad);

    let missed = model_at(&inv, |_| {}, at("2026-12-06T04:00:00Z"));
    let shop_job = &env(&missed, "shop", Staging).cronjobs[0];
    assert_eq!(shop_job.status.level, Level::Warn);
    assert_eq!(shop_job.status.text, "missed a run");
    // Keeper's keys-backup never ran and its first slot (03:30) has passed
    assert_eq!(env(&missed, "keeper", Staging).cronjobs[0].status.text, "missed its first run");
}

#[test]
fn a_certificate_close_to_expiry_needs_a_look_an_expired_one_is_broken() {
    let inv = load_inventory();
    let soon = model_at(&inv, |_| {}, at("2027-02-20T00:00:00Z"));
    assert_eq!(env(&soon, "shop", Staging).certificates[0].status.level, Level::Warn);
    let late = model_at(&inv, |_| {}, at("2027-03-02T00:00:00Z"));
    assert_eq!(env(&late, "shop", Staging).certificates[0].status.text, "expired");
}

#[test]
fn a_resource_the_api_would_not_list_makes_health_unknown_never_green() {
    let inv = load_inventory();
    let m = model_at(
        &inv,
        |s| {
            s.items.insert(Resource::Backups, vec![]);
            s.errors.insert(Resource::Backups, "HTTP 403: the ClusterRole does not allow listing this".into());
        },
        now(),
    );
    assert_eq!(m.platform.level, Level::Unknown);
    assert_eq!(m.level, Level::Unknown);
    assert!(m.platform.problems.contains(&"backups: HTTP 403: the ClusterRole does not allow listing this".to_owned()));
    // The databases cannot be judged without their backups
    assert_eq!(env(&m, "shop", Production).databases[0].backups.level, Level::Unknown);
}

#[test]
fn an_application_in_inventory_md_with_no_namespace_is_listed_with_no_environments() {
    let inv = load_inventory();
    let m =
        model_at(&inv, |s| s.items.get_mut(&Resource::Namespaces).unwrap().retain(|n| !n["metadata"]["name"].as_str().unwrap().starts_with("market")), now());
    assert!(app(&m, "market").envs.is_empty());
    assert_eq!(app(&m, "market").level, Level::Idle);
}

#[test]
fn an_application_only_on_the_cluster_gets_a_name_from_its_id() {
    let inv = load_inventory();
    let m = model_at(&inv, |s| s.items.get_mut(&Resource::Namespaces).unwrap().push(json!({ "metadata": { "name": "new-thing-staging" } })), now());
    let a = app(&m, "new-thing");
    assert_eq!(a.name, "New Thing");
    assert!(a.section.is_none());
    // Listed after the applications inventory.md describes
    assert_eq!(m.apps.last().unwrap().id, "new-thing");
}

// ---------------------------------------------------------------- helpers

#[test]
fn worst_picks_the_most_serious_level() {
    assert_eq!(worst([Level::Ok, Level::Idle, Level::Warn], Level::Idle), Level::Warn);
    assert_eq!(worst([Level::Ok, Level::Unknown], Level::Idle), Level::Unknown);
    assert_eq!(worst([Level::Warn, Level::Bad, Level::Unknown], Level::Idle), Level::Bad);
    assert_eq!(worst([], Level::Unknown), Level::Unknown);
}

#[test]
fn splits_image_references() {
    assert_eq!(
        split_image("docker.io/example/blog:6.78.0@sha256:abc"),
        ImageRef { repository: "docker.io/example/blog".into(), tag: Some("6.78.0".into()), digest: Some("sha256:abc".into()) }
    );
    assert_eq!(split_image("localhost:5000/x"), ImageRef { repository: "localhost:5000/x".into(), tag: None, digest: None });
    assert_eq!(split_image("nginx:1.29"), ImageRef { repository: "nginx".into(), tag: Some("1.29".into()), digest: None });
}

#[test]
fn links_only_github_sources() {
    assert_eq!(
        github_commit_url(Some("ssh://git@github.com/example/cluster-config"), "a").as_deref(),
        Some("https://github.com/example/cluster-config/commit/a")
    );
    assert_eq!(github_commit_url(Some("https://github.com/o/r.git"), "a").as_deref(), Some("https://github.com/o/r/commit/a"));
    assert_eq!(github_commit_url(Some("https://gitlab.com/o/r"), "a"), None);
    assert_eq!(parse_revision(Some(&format!("v0.2.1@sha1:{}", "c".repeat(40))), None).unwrap().r#ref, "v0.2.1");
}
