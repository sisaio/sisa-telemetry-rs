# Crate: sisa-telemetry

Status: **Implemented** in 0.1.0 · Published: yes · Label: `area:telemetry` · Commit scope: `telemetry`

## Purpose

The crate applications depend on. One `init` sets up logs on stdout and OTLP traces and metrics,
installs the W3C propagators, and returns a guard that flushes on shutdown. It re-exports
[the core](core.md), so a service depends on no OpenTelemetry crate directly. It is not a
backend, and library crates never depend on it: it installs process-wide providers, which only
the application may do, once.

## Public contract

```rust
pub use sisa_telemetry_core::*;

pub fn init(settings: &TelemetrySettings, resource: ServiceResource)
    -> Result<TelemetryGuard, TelemetryError>;

pub fn reload_log_filter(filter: &str) -> Result<(), TelemetryError>;

pub struct ServiceResource { /* ... */ }
impl ServiceResource {
    pub fn new(name: &'static str, version: &'static str) -> Self;
    pub fn with_namespace(self, namespace: impl Into<String>) -> Self;
    pub fn with_environment(self, environment: impl Into<String>) -> Self;
    pub fn with_attribute(self, key: impl Into<String>, value: impl Into<String>) -> Self;
}

pub struct TelemetryGuard { /* ... */ }
impl TelemetryGuard {
    pub fn shutdown(self, budget: Duration) -> Result<(), TelemetryError>;
}

#[cfg(feature = "prometheus")]
pub fn prometheus_text() -> String;

#[cfg(any(feature = "reqwest", feature = "axum"))]
pub mod http {
    #[cfg(feature = "reqwest")]
    pub struct TracingMiddleware; // impl reqwest_middleware::Middleware, Default
    #[cfg(feature = "axum")]
    pub struct TraceLayer; // impl tower::Layer<S>, Default
    #[cfg(feature = "axum")]
    pub struct TraceService<S> { /* ... */ } // impl tower::Service<http::Request<B>>
}

#[cfg(feature = "tonic")]
pub mod grpc {
    pub struct TraceClientLayer { /* ... */ } // impl tower::Layer<S>, Default
    impl TraceClientLayer {
        pub fn for_server(address: impl Into<Arc<str>>, port: u16) -> Self;
    }
    pub struct TraceClientService<S> { /* ... */ } // impl tower::Service<http::Request<B>>
}

#[cfg(feature = "testing")]
pub mod testing {
    pub fn capture() -> Captured;
    // Captured::spans(), ::span(name), ::metric(name), ::check_catalog(crate_catalog), ::clear()
}
```

| Item | For |
| --- | --- |
| `init` | Sets everything up, once, first thing in `main` |
| `reload_log_filter` | Replaces the `log.filter` that `init` installed, as for an admin endpoint that turns on `debug` while an incident lasts |
| `TelemetrySettings` and `OtlpSettings`, `TracesSettings`, `MetricsSettings`, `LogSettings`, `ResourceSettings` | The `[telemetry]` section of a config file, as [Formats](../formats.md#settings) lists it. All deserialize, all have defaults, all are `#[non_exhaustive]` |
| `OtlpProtocol`, `TracesSampler`, `LogFormat` | The values of `otlp.protocol`, `traces.sampler` and `log.format` |
| `ServiceResource` | The service's name and version, and optionally its namespace, environment and extra attributes |
| `TelemetryGuard` | Flushes and shuts the providers down on drop, or with `shutdown(budget)`, where the budget bounds the wait for the spans |
| `TelemetryError` | Why `init` or `shutdown` failed |
| Feature `prometheus`: `prometheus_text` | The metrics in the Prometheus text format, for an admin port's `/metrics` handler |
| Feature `tonic`: `grpc::TraceClientLayer` | A client span on each outgoing gRPC or Connect call, with the trace headers written into the request, for a tonic channel or a tower-based Connect client |
| Feature `testing`: `testing::capture`, `Captured`, `CapturedMetric`, `CapturedPoint`, `SpanData` | In-memory capture for tests, as a dev-dependency, and `check_catalog`, which checks the captured metrics against the calling crate's [metric catalog](../formats.md#span-and-metric-names-per-crate) and the shared one |

## Behaviour

`init` does these in order, and fails before installing anything:

1. Parses `log.filter`.
2. With `enabled = true`: picks the protocol, builds the [resource](../formats.md#resource), and
   builds the exporters and their providers.
   - Traces: a batch span processor, and the sampler from `traces.sampler` and `traces.ratio`.
   - Metrics: a periodic reader that pushes every `metrics.interval`, and a view that gives
     every instrument the `metrics.cardinality_limit`.
     With the `prometheus` feature, a second reader fills a Prometheus registry, which
     `prometheus_text` encodes on each call; the push goes on beside it.
   - Logs, with `log.otlp = true`: a third exporter and a logger provider with a batch
     processor.
3. Installs the global `tracing` subscriber: the filter, a layer that keeps each span's
   sisa-context fields, the fmt layer (JSON or pretty, on stdout, with those fields and the
   trace id added to each JSON line), the layer that turns spans into OpenTelemetry spans and,
   with `log.otlp`, the layer that turns events into OpenTelemetry log records, with the trace
   and span ids of the span they are in. The last two leave out what the crates the exporters
   run on record (`opentelemetry*`, `tonic`, `hyper`, `hyper_util`, `reqwest`, `h2`), so an
   export doesn't trace or log itself.
4. Sets the global tracer provider, meter provider and propagators: W3C trace context, then
   baggage.
5. In a Linux container on cgroup v2, registers the [container metrics](../formats.md#container-metrics)
   on the meter provider, under this crate's scope. It finds the process's cgroup from
   `/proc/self/cgroup` under `/sys/fs/cgroup`, and registers nothing where that cgroup has no
   `cpu.stat` or `memory.current`: on macOS, under cgroup v1, or in the host's root cgroup. Each
   export reads the files again, and a file that can't be read skips its metric for that export.

With `enabled = false` only the filter and the fmt layer are installed: no provider, no
propagator, no exporter.

`init` keeps a handle to the filter it installs, and `reload_log_filter` parses a new one and
swaps it in for the whole process, spans included. A filter that doesn't parse leaves the
current one in place. Under `testing::capture`, or before `init`, there is no filter to swap.

`prometheus_text` returns an empty string when no `init` with `enabled = true` has run, as
under `testing::capture`. The Prometheus exporter adds `_total` to counters and the unit to the
name, such as `_seconds`, and the scope as `otel_scope_name`.

`TracingMiddleware` opens a client span per request, named after the method, writes the trace
headers of that span into the request, and records `http.client.request.duration`. `url.full`
leaves out the credentials, the query and the fragment, which can carry secrets. A status of 400
or more, or no response, marks the span as an error. Without a response, the span and metric
record `error.type=_OTHER`. The caller gets the original error. Its message and sources can
include the full URL, so the middleware leaves them out of the span.

`TraceLayer` opens a server span per request and continues the caller's trace from its headers
before the inner service runs. A request is an RPC call when its content type starts with
`application/grpc` (`rpc.system=grpc`) or `application/connect+`, or it has a
`connect-protocol-version` header (`connect_rpc`), and its path is `/{service}/{method}`.
Parameterized axum routes always use HTTP conventions. An RPC span is named
`{service}/{method}` and records `rpc.server.call.duration`.
Any other request is named `{method} {route}`, with the route axum matched, and records
`http.server.request.duration`.
A 5xx status, or for gRPC a `grpc-status` in the response headers of UNKNOWN, DEADLINE_EXCEEDED,
UNIMPLEMENTED, INTERNAL, UNAVAILABLE or DATA_LOSS, marks the span as an error. A `grpc-status`
sent in trailers after a streamed body isn't read. The RPC metric includes `rpc.service` and
`rpc.method` only for a static matched route and omits them for UNIMPLEMENTED. Without a
matched route, as with tonic's server layer, the names appear only on the span.
Durations run until the response headers are ready, not until the body is sent. An
`x-request-id` header of up to 128 printable characters, such as one tower-http's
`SetRequestIdLayer` sets in front, is recorded on the span as `sisa.request_id`, so the JSON log
lines of the request carry it with no span of their own.

`TraceClientLayer` opens a client span per call, named `{service}/{method}` from the request
path, writes the trace headers of that span into the request, and records
`rpc.client.call.duration`. `rpc.system` is `connect_rpc` for a request with an
`application/connect+` content type or a `connect-protocol-version` header, and `grpc`
otherwise. Any `grpc-status` but OK in the response headers, a Connect response of 400 or more,
or no response marks the span as an error. For gRPC, a non-2xx HTTP response without a
`grpc-status` header also marks the span as an error. The span and duration metric then use
the HTTP status code as `error.type`. A 2xx response can still carry its gRPC status in trailers.

A tonic channel adds the authority below the layer,
so the calls of a generated client carry only a path: a layer made with `for_server` records the
server it names as `server.address` and `server.port`, and one made with `default` records
neither. A URI with an authority wins over the named server. As on the server, a `grpc-status` in trailers isn't
read.

Where an `OTEL_*` variable matches a setting, the variable wins
([Formats](../formats.md#settings)). The SDK and the exporters read most of them themselves, but
a value given in code would win over them, so `init` passes a setting on only when its variable
is unset. `OTEL_EXPORTER_OTLP_PROTOCOL` and `OTEL_SERVICE_NAME` it reads itself.

An HTTP exporter takes an endpoint given in code as it is, so `init` adds `/v1/traces` and
`/v1/metrics`, and `/v1/logs`, to `otlp.endpoint`. Before building any exporter, `init` checks the
configured header names and values for the selected transport. gRPC sends literal values as
sensitive metadata. HTTP checks the result of the exporter's single percent-decoding pass.
If decoding fails, the exporter uses the original value and `init` checks that instead.

`TelemetryGuard::shutdown(budget)` calls the tracer provider's `shutdown_with_timeout(budget)`,
which flushes the span queue, then the logger provider's with what is left of the budget, and
then the meter provider's, which exports once more. In
OpenTelemetry 0.33 the meter provider ignores the timeout and waits up to a fixed 5 seconds, so
the call can take the budget plus 5 seconds. Dropping the guard does the same with a budget of 5
seconds. Whatever isn't sent by then is lost, and `shutdown` says so with `Shutdown`.

`shutdown` blocks the calling thread. With the gRPC exporter the last export runs on the Tokio
runtime: calling it from a multi-thread runtime works, directly or through `spawn_blocking`,
which is what the example and the tests do. On a current-thread runtime it isn't tested, and a
direct call is expected to wait out its budget, since it blocks the only thread that could run
the export.

`testing::capture()` installs, once per test binary, a tracer provider with an in-memory
exporter that takes each span as it ends, a meter provider with an on-demand reader and a
cardinality limit of 2000, the same OpenTelemetry layer and the same propagators. The sampler is
the SDK's default: every new trace is kept, and a span continued from headers that say "not
sampled" is not. It installs no log filter and no fmt layer, so every span is created and no
log line is printed. Later calls return the same handle.

`Captured::metric` collects a fresh snapshot on the calling thread. It retains no export
history and returns `None` if collection fails or the metric is absent. Counters keep their
cumulative totals across reads and `clear`. A failed collection fails the catalog check.
`Captured::check_catalog` collects once and compares each metric named `sisa.*` or
listed in the catalog with its entry there. The catalog is the calling crate's own file, passed
in as JSON, and the shared convention metrics in this crate's `catalog/metrics.json`, which is
compiled in. A crate file that doesn't parse, or lists a shared metric again, fails the check
before any metric is compared.

## Guarantees and limits

The library's guarantees are in [Architecture](../architecture.md#guarantees-and-limits). This
crate's own:

- `init` either installs everything or nothing: every step that can fail runs before the
  subscriber is installed. A failed `init` may have built exporters, which are dropped.
- A header value never appears in `Debug`, in an error or in a log line of this crate.
- The settings' field names and defaults are part of the public API.
- The exporters are built without TLS in 0.1.0, so an `https` endpoint doesn't work.
- Only `tracing` events reach the logs: no bridge from the `log` crate is installed.
- A JSON log line on stdout also carries the sisa-context fields of its spans and the trace and
  span ids at its top level ([Formats](../formats.md#log-lines)); a pretty line doesn't. The
  OTLP log records of `log.otlp` carry the trace and span ids.
- The container metrics need no setting and no dependency, and `testing::capture` doesn't
  register them. They cost five series per process. OTLP and Prometheus share the
  [CPU utilization baseline](../formats.md#container-metrics) and sample it one at a time.
- `testing::capture` and `init` can't share a process: each installs the global subscriber.
- Tests in one binary share what `capture` holds when they run in one process, as under
  `cargo test`. Give each test's spans and metrics names of their own.

## Errors

| Type | Says |
| --- | --- |
| `TelemetryError::LogFilter` | `log.filter`, or the filter given to `reload_log_filter`, isn't valid filter syntax |
| `TelemetryError::Header` | A name or value in `otlp.headers` can't be sent; it names the header and leaves the value out |
| `TelemetryError::Protocol` | `OTEL_EXPORTER_OTLP_PROTOCOL` names a protocol other than `grpc` and `http/protobuf` |
| `TelemetryError::NoRuntime` | The gRPC protocol was picked and `init` was called outside a Tokio runtime |
| `TelemetryError::Exporter` | An exporter couldn't be built, as from an endpoint that isn't a URL |
| `TelemetryError::AlreadyInitialized` | A global `tracing` subscriber is installed already |
| `TelemetryError::NotInitialized` | `reload_log_filter` was called with no subscriber from `init` installed |
| `TelemetryError::Shutdown` | A provider reported a failed or timed-out shutdown, as when the Collector is down; what it still held is lost |

The enum is `#[non_exhaustive]`. A Collector that is down is not an error from `init`: export
failures are log lines from the `opentelemetry` crates.

## Formats

The [settings](../formats.md#settings), the [resource](../formats.md#resource) and the
[trace headers](../formats.md#trace-headers) the installed propagators write.

## Open questions

- Which crypto provider the exporters use for TLS, so an `https` endpoint works
  ([roadmap](../../ROADMAP.md#open-questions)).
