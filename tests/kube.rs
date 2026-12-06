use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use inventory_ui::kube::{KubeError, ListFuture, Lister, Resource, SnapshotCache, take_snapshot};
use inventory_ui::time::Clock;
use serde_json::json;

struct Fake {
    calls: AtomicUsize,
    fail: Vec<(Resource, &'static str)>,
}

impl Lister for Fake {
    fn list(&self, resource: Resource) -> ListFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let fail = self.fail.iter().find(|(r, _)| *r == resource).map(|(_, m)| *m);
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            match fail {
                Some(m) => Err(KubeError(m.into())),
                None => Ok(vec![json!({ "metadata": { "name": resource.name() } })]),
            }
        })
    }
}

fn fake(fail: Vec<(Resource, &'static str)>) -> Arc<Fake> {
    Arc::new(Fake { calls: AtomicUsize::new(0), fail })
}

fn clock(at: Arc<Mutex<DateTime<Utc>>>) -> Clock {
    Arc::new(move || *at.lock().unwrap())
}

#[tokio::test]
async fn lists_every_resource_and_one_failure_only_blanks_that_resource() {
    let lister = fake(vec![(Resource::Backups, "HTTP 403: the ClusterRole does not allow listing this")]);
    let s = take_snapshot(lister, &clock(Arc::new(Mutex::new(Utc::now())))).await;
    assert_eq!(s.items.keys().copied().collect::<Vec<_>>(), Resource::ALL);
    assert!(s.get(Resource::Backups).is_empty());
    assert_eq!(s.get(Resource::Pods).len(), 1);
    assert_eq!(s.errors.into_iter().collect::<Vec<_>>(), [(Resource::Backups, "HTTP 403: the ClusterRole does not allow listing this".to_owned())]);
}

#[tokio::test]
async fn caches_for_the_ttl_and_shares_one_snapshot_between_concurrent_requests() {
    let t0 = Utc::now();
    let at = Arc::new(Mutex::new(t0));
    let lister = fake(vec![]);
    let cache = SnapshotCache::new(lister.clone(), Duration::from_secs(10), clock(at.clone()));
    let (a, b) = tokio::join!(cache.get(), cache.get());
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(lister.calls.load(Ordering::SeqCst), Resource::ALL.len());
    *at.lock().unwrap() = t0 + TimeDelta::milliseconds(9_999);
    assert!(Arc::ptr_eq(&cache.get().await, &a));
    *at.lock().unwrap() = t0 + TimeDelta::milliseconds(10_000);
    assert!(!Arc::ptr_eq(&cache.get().await, &a));
    assert_eq!(lister.calls.load(Ordering::SeqCst), Resource::ALL.len() * 2);
}

#[test]
fn resource_paths_are_cluster_wide_lists() {
    for r in Resource::ALL {
        assert!(r.path().ends_with(&format!("/{}", r.name())), "{}", r.path());
        assert!(!r.path().contains("secrets") && !r.path().contains("configmaps"));
    }
}
