# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0](https://github.com/sisaio/sisa-telemetry-rs/compare/v0.1.0...v0.2.0) - 2026-12-29

### Added

- Export logs with `log.otlp`, change filtering at runtime with `reload_log_filter`, and correlate JSON logs with trace IDs and request context.
- Instrument reqwest clients, axum servers and gRPC or Connect calls. Use `TraceClientLayer::for_server` when a tonic client sends only the path.
- Capture a printable `x-request-id` of up to 128 characters on server spans.
- Expose Prometheus metrics and report container CPU and memory usage on cgroup v2.
- Check captured metrics against your crate's catalog with `Captured::check_catalog`.
- Opt into parameterized SQL capture or bounded tenant labels in libraries that honor `traces.capture_sql` and `metrics.tenant_label`.

### Changed

- Call `continue_from` or `link_from` before `record_error`. Checking whether the span is recording starts it. Non-recording spans skip error formatting, and recorded errors include up to 32 sources.
- RPC server metrics include service and method labels only for static matched routes and omit them for UNIMPLEMENTED. With tonic, group by `rpc.system` and use spans for method details.
- Test metric lookups collect fresh snapshots without retaining export history. Counters stay cumulative across `clear()`.

### Fixed

- Mark gRPC client spans as failed on non-2xx HTTP responses without a gRPC status.
- Handle overlapping CPU samples and counter resets without reporting spurious usage.
- Stop returning stale gauge values after observations cease and report collection errors during catalog checks.

### Security

- Keep transport error URLs and their query parameters out of HTTP client spans. Failures without a response use `error.type=_OTHER`.
- Validate configured OTLP headers before building exporters. For HTTP, write a literal percent sign as `%25`. gRPC reads values literally.

## [0.1.0](https://github.com/sisaio/sisa-telemetry-rs/releases/tag/v0.1.0) - 2026-11-21

### Added

- *(core)* add propagation, record_error and the metric helpers

### Fixed

- *(core)* add no link to a span that has started

### Other

- Initial commit
