mod common;

use inventory_ui::model::build;
use inventory_ui::render::{self, PageContext};
use serde_json::json;

#[test]
fn text_from_the_cluster_never_becomes_markup() {
    let inv = common::load_inventory();
    let mut s = common::load_snapshot();
    let evil = "<img src=x onerror=\"alert(1)\">";
    let pod = s.items.get_mut(&inventory_ui::kube::Resource::Pods).unwrap().iter_mut().find(|p| p["metadata"]["namespace"] == "keeper-staging").unwrap();
    pod["status"]["phase"] = json!("Failed");
    pod["status"]["reason"] = json!(evil);
    pod["status"]["containerStatuses"][0]["lastState"] = json!({ "terminated": { "reason": evil, "finishedAt": "2026-12-05T22:00:00Z" } });
    let m = build(&s, &inv, common::now());
    let ctx = PageContext {
        model: &m,
        inventory: &inv,
        user: Some("\"><b>x</b>"),
        version: "1",
        commit: "c",
        cluster_name: "<c>",
        now: common::now(),
        style_version: "v",
    };
    let app = m.apps.iter().find(|a| a.id == "keeper").unwrap();
    for page in [render::app(&ctx, app), render::home(&ctx)] {
        assert!(!page.contains("<img"), "{page}");
        assert!(!page.contains("<b>x</b>") && !page.contains("<c>"));
        assert!(page.contains("&lt;c&gt;"));
    }
    assert!(render::app(&ctx, app).contains("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;"));
}
