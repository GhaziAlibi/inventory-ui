//! OpenTelemetry tracing, off unless OTEL_EXPORTER_OTLP_ENDPOINT is set. Spans go over OTLP/HTTP
//! (protobuf). The service name and extra resource attributes come from OTEL_SERVICE_NAME and
//! OTEL_RESOURCE_ATTRIBUTES. Spans hold the method, route and path, never headers (the Cloudflare
//! Access token travels in one) or response bodies.

use opentelemetry::KeyValue;
use opentelemetry_otlp::{SpanExporter, WithExportConfig as _, WithHttpConfig as _};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::SdkTracerProvider;

pub fn init(version: &str) -> Result<Option<SdkTracerProvider>, String> {
    let endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").unwrap_or_default();
    if endpoint.trim().is_empty() {
        return Ok(None);
    }
    // The exporter runs on its own thread, so it uses a blocking client. Built-in roots: the image
    // has no CA store.
    let client = reqwest::blocking::Client::builder()
        .tls_backend_preconfigured(crate::tls::public_roots())
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("cannot build the OTLP client: {e}"))?;
    let base = endpoint.trim().trim_end_matches('/');
    let exporter = SpanExporter::builder()
        .with_http()
        .with_http_client(client)
        .with_endpoint(format!("{base}/v1/traces"))
        .build()
        .map_err(|e| format!("cannot build the OTLP exporter: {e}"))?;
    let resource = Resource::builder().with_attribute(KeyValue::new("service.version", version.to_owned())).build();
    let provider = SdkTracerProvider::builder().with_batch_exporter(exporter).with_resource(resource).build();
    opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
    opentelemetry::global::set_tracer_provider(provider.clone());
    Ok(Some(provider))
}
