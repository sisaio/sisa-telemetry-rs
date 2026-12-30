# Roadmap

What shipped is in the [changelog](CHANGELOG.md). The issues and their milestones show the work in
progress. Each milestone is a release, and the milestones on GitHub come from
[.github/milestones.yml](.github/milestones.yml).

| Milestone | Status | Goal |
| --- | --- | --- |
| 0.1.0 | Released | The core: `propagation`, `record_error`, the meter and duration-histogram helpers, the attribute names. The main crate: `init` with JSON or pretty logs, OTLP traces and metrics, the W3C propagators, the guard, and the `testing` feature. The [instrumenting guide](docs/instrumenting.md). |
| 0.2.0 | Released | The metric catalog and the test that checks every sisa metric against it, the HTTP helpers (a reqwest middleware and a tower layer for axum, tonic and Connect) and a client layer for gRPC and Connect calls, and the Prometheus `/metrics` option |
| 0.3.0 | Released early, in 0.2.0 | OTLP logs, changing the log filter at runtime, and the sisa-context fields on every event |
| 0.4.0 | Planned | Grafana dashboards, SLO and alert rules, and a reference Collector configuration |
| 1.0.0 | Planned | The stable API, after OpenTelemetry Rust tracing leaves beta, so the public API needs no other break |

## Open questions

- **TLS to the Collector.** The exporters are built without TLS, which suits a Collector
  beside the service. An `https` endpoint, as a SaaS backend has, needs a crypto provider (ring
  or aws-lc) picked for both the gRPC and the HTTP exporter.

## Later

Ideas that wait until users ask for them:

- A `sisa.telemetry.export_failures` counter; an export that fails is a log line today.
- Profiling, through Pyroscope.
