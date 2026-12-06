//! JSON logs, one object per line on stdout, with the trace and span of the request that wrote
//! them. Never pass secrets or Access tokens in `fields`.

use std::io::Write;
use std::sync::Arc;

use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

type Sink = dyn Fn(&str) + Send + Sync;

#[derive(Clone)]
pub struct Logger {
    level: Level,
    base: Arc<Map<String, Value>>,
    sink: Arc<Sink>,
}

impl Logger {
    /// Writes to stdout
    pub fn new(level: Level, service: &str, environment: &str, version: &str) -> Self {
        Self::with_sink(level, service, environment, version, |line| {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{line}");
        })
    }

    /// Writes each line to `sink` (tests)
    pub fn with_sink(level: Level, service: &str, environment: &str, version: &str, sink: impl Fn(&str) + Send + Sync + 'static) -> Self {
        let mut base = Map::new();
        base.insert("service".into(), service.into());
        base.insert("environment".into(), environment.into());
        base.insert("version".into(), version.into());
        Logger { level, base: Arc::new(base), sink: Arc::new(sink) }
    }

    pub fn debug(&self, message: &str, fields: Value) {
        self.log(Level::Debug, message, fields);
    }
    pub fn info(&self, message: &str, fields: Value) {
        self.log(Level::Info, message, fields);
    }
    pub fn warn(&self, message: &str, fields: Value) {
        self.log(Level::Warn, message, fields);
    }
    pub fn error(&self, message: &str, fields: Value) {
        self.log(Level::Error, message, fields);
    }

    fn log(&self, level: Level, message: &str, fields: Value) {
        if level < self.level {
            return;
        }
        let mut line = Map::new();
        line.insert("timestamp".into(), crate::time::iso(chrono::Utc::now()).into());
        line.insert("level".into(), level.as_str().into());
        line.insert("message".into(), message.into());
        for (k, v) in self.base.iter() {
            line.insert(k.clone(), v.clone());
        }
        let cx = opentelemetry::Context::current();
        let span = cx.span();
        let sc = span.span_context();
        if sc.is_valid() {
            line.insert("trace_id".into(), sc.trace_id().to_string().into());
            line.insert("span_id".into(), sc.span_id().to_string().into());
        }
        if let Value::Object(extra) = fields {
            line.extend(extra);
        }
        (self.sink)(&Value::Object(line).to_string());
    }
}
