//! Shared by the test files. The fixtures describe the fictional cluster demo-1 a few minutes
//! before `now()`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use inventory_ui::inventory::{self, Inventory};
use inventory_ui::kube::{Resource, Snapshot};
use serde_json::Value;

pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn inventory_path() -> PathBuf {
    fixtures().join("inventory.md")
}

pub fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
}

pub fn now() -> DateTime<Utc> {
    at("2026-12-05T22:30:00Z")
}

pub fn load_snapshot() -> Snapshot {
    let mut items = BTreeMap::new();
    for r in Resource::ALL {
        let text = std::fs::read_to_string(fixtures().join(format!("{}.json", r.name()))).unwrap();
        let mut parsed: Value = serde_json::from_str(&text).unwrap();
        items.insert(r, parsed["items"].take().as_array().cloned().unwrap());
    }
    Snapshot { taken_at: now(), items, errors: BTreeMap::new() }
}

pub fn load_inventory() -> Inventory {
    inventory::parse(&std::fs::read_to_string(inventory_path()).unwrap())
}

/// The object of `resource` named `name` in `namespace`, to change for one test
pub fn find<'a>(s: &'a mut Snapshot, resource: Resource, namespace: &str, name: &str) -> &'a mut Value {
    s.items
        .get_mut(&resource)
        .unwrap()
        .iter_mut()
        .find(|o| o["metadata"]["name"] == name && o["metadata"]["namespace"].as_str().unwrap_or("") == namespace)
        .unwrap_or_else(|| panic!("fixture {resource} {namespace}/{name} not found"))
}

pub fn condition<'a>(o: &'a mut Value, kind: &str) -> &'a mut Value {
    o["status"]["conditions"].as_array_mut().unwrap().iter_mut().find(|c| c["type"] == kind).unwrap_or_else(|| panic!("no {kind} condition"))
}

/// Sets the fields of `patch` on the object `o`
pub fn assign(o: &mut Value, patch: Value) {
    for (k, v) in patch.as_object().unwrap() {
        o[k] = v.clone();
    }
}
