//! inventory-ui: a read-only web view of an `inventory.md` and the live state of the Kubernetes
//! cluster it describes. Server-rendered HTML, no client-side scripts.

pub mod access;
pub mod check;
pub mod config;
pub mod cron;
pub mod inventory;
pub mod kube;
pub mod log;
pub mod model;
pub mod render;
pub mod server;
pub mod telemetry;
pub mod time;
pub mod tls;
