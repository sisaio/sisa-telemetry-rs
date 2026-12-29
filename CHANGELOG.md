# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0](https://github.com/sisaio/sisa-telemetry-rs/compare/v0.1.0...v0.2.0) - 2026-12-29

### Added

- *(telemetry)* report container CPU and memory from cgroup v2
- *(telemetry)* put the request id on TraceLayer's server span
- *(telemetry)* [**breaking**] name the server a TraceClientLayer calls
- *(telemetry)* add a client layer for gRPC and Connect calls
- *(telemetry)* [**breaking**] check each crate's own metric catalog
- *(telemetry)* add the reqwest middleware and the tower trace layer
- *(telemetry)* put the sisa-context fields and trace id on log lines
- *(telemetry)* export logs over OTLP with log.otlp
- *(telemetry)* serve metrics in the Prometheus text format
- *(telemetry)* add the metric catalog and check_catalog
- *(telemetry)* change the log filter at runtime with reload_log_filter
- *(telemetry)* add the capture_sql and tenant_label settings

### Changed

- *(telemetry)* collect test metrics on demand
- *(telemetry)* filter context fields before formatting

### Fixed

- *(core)* [**breaking**] skip inactive error recording and bound source chains
- *(telemetry)* serialize CPU samples and handle counter resets
- *(telemetry)* flag HTTP failures without a gRPC status
- *(telemetry)* validate OTLP headers before building exporters
- *(telemetry)* [**breaking**] restrict RPC metric labels to static routes
- *(telemetry)* record the Connect status, skip an unknown address

### Security

- *(telemetry)* keep transport error URLs out of client spans

## [0.1.0](https://github.com/sisaio/sisa-telemetry-rs/releases/tag/v0.1.0) - 2026-11-21

### Added

- *(core)* add propagation, record_error and the metric helpers

### Fixed

- *(core)* add no link to a span that has started

### Other

- Initial commit
