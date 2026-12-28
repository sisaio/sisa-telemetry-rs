//! The HTTP helpers: a reqwest call through `TracingMiddleware` to an axum server behind
//! `TraceLayer` is one trace, and gRPC calls follow the RPC conventions.

use axum::{
    Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use reqwest_middleware::{ClientBuilder, reqwest::Client};
use sisa_telemetry::{
    http::{TraceLayer, TracingMiddleware},
    opentelemetry::{
        KeyValue,
        trace::{SpanKind, Status},
    },
    testing,
};

fn attribute(span: &testing::SpanData, key: &str) -> Option<String> {
    let found = span.attributes.iter().find(|each| each.key.as_str() == key);
    found.map(|each| each.value.as_str().into_owned())
}

// Serves `app` behind `TraceLayer` on a free local port, and returns its base URL.
async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free local port");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        axum::serve(listener, app.layer(TraceLayer::default()))
            .await
            .expect("the test server runs");
    });
    format!("http://{address}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_through_the_middleware_continues_on_the_server() {
    let captured = testing::capture();
    let base = serve(Router::new().route("/orders/{id}", get(|| async { "{}" }))).await;
    let client = ClientBuilder::new(Client::new())
        .with(TracingMiddleware::default())
        .build();

    let response = client
        .get(format!("{base}/orders/7?token=secret"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    let client_span = captured.span("GET").unwrap();
    let server_span = captured.span("GET /orders/{id}").unwrap();
    assert_eq!(client_span.span_kind, SpanKind::Client);
    assert_eq!(server_span.span_kind, SpanKind::Server);
    assert_eq!(
        server_span.span_context.trace_id(),
        client_span.span_context.trace_id()
    );
    assert_eq!(
        server_span.parent_span_id,
        client_span.span_context.span_id()
    );
    assert_eq!(
        attribute(&client_span, "url.full"),
        Some(format!("{base}/orders/7"))
    );
    assert_eq!(
        attribute(&client_span, "http.response.status_code").as_deref(),
        Some("200")
    );
    assert_eq!(
        attribute(&server_span, "http.route").as_deref(),
        Some("/orders/{id}")
    );
    assert!(captured.metric("http.client.request.duration").is_some());
    let server_duration = captured.metric("http.server.request.duration").unwrap();
    assert_eq!(server_duration.unit, "s");
    // The HTTP metrics are shared conventions, so this crate adds no catalog of its own.
    captured.check_catalog("[]").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_error_marks_the_span() {
    let captured = testing::capture();
    let base =
        serve(Router::new().route("/broken", get(|| async { StatusCode::SERVICE_UNAVAILABLE })))
            .await;

    Client::new()
        .get(format!("{base}/broken"))
        .send()
        .await
        .unwrap();

    let span = captured.span("GET /broken").unwrap();
    assert!(matches!(span.status, Status::Error { .. }));
    assert_eq!(attribute(&span, "error.type").as_deref(), Some("503"));
}

#[tokio::test]
async fn rpc_headers_cannot_turn_route_parameters_into_metric_labels() {
    let captured = testing::capture();
    let base = serve(Router::new().route("/items/{id}", get(|| async { "ok" }))).await;
    let client = Client::new();
    for id in ["first", "second"] {
        client
            .get(format!("{base}/items/{id}"))
            .header("connect-protocol-version", "1")
            .send()
            .await
            .unwrap();
    }

    let metric = captured.metric("http.server.request.duration").unwrap();
    let route = metric.points.iter().find(|point| {
        point
            .attributes
            .contains(&KeyValue::new("http.route", "/items/{id}"))
    });
    assert_eq!(route.unwrap().count, 2);
}

#[tokio::test]
async fn only_a_registered_rpc_route_supplies_metric_labels() {
    let captured = testing::capture();
    let base = serve(Router::new().route("/shop.Stock/Get", post(|| async { "ok" }))).await;
    for path in ["shop.Stock/Get", "unknown.One/Foo", "unknown.Two/Bar"] {
        Client::new()
            .post(format!("{base}/{path}"))
            .header("content-type", "application/grpc")
            .send()
            .await
            .unwrap();
    }

    let metric = captured.metric("rpc.server.call.duration").unwrap();
    assert!(metric.points.iter().any(|point| {
        point
            .attributes
            .contains(&KeyValue::new("rpc.service", "shop.Stock"))
            && point
                .attributes
                .contains(&KeyValue::new("rpc.method", "Get"))
    }));
    assert!(metric.points.iter().any(|point| {
        point.count == 2 && point.attributes == [KeyValue::new("rpc.system", "grpc")]
    }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grpc_call_follows_the_rpc_conventions() {
    let captured = testing::capture();
    // A trailers-only gRPC response: INTERNAL, in the headers of an HTTP 200.
    let failing = || async {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/grpc".parse().unwrap());
        headers.insert("grpc-status", "13".parse().unwrap());
        headers
    };
    let base = serve(Router::new().route("/shop.Orders/Place", post(failing))).await;

    Client::new()
        .post(format!("{base}/shop.Orders/Place"))
        .header("content-type", "application/grpc")
        .send()
        .await
        .unwrap();

    let span = captured.span("shop.Orders/Place").unwrap();
    assert_eq!(attribute(&span, "rpc.system").as_deref(), Some("grpc"));
    assert_eq!(
        attribute(&span, "rpc.service").as_deref(),
        Some("shop.Orders")
    );
    assert_eq!(attribute(&span, "rpc.method").as_deref(), Some("Place"));
    assert_eq!(
        attribute(&span, "rpc.grpc.status_code").as_deref(),
        Some("13")
    );
    assert!(matches!(span.status, Status::Error { .. }));
    assert!(captured.metric("rpc.server.call.duration").is_some());
    // The HTTP metrics are shared conventions, so this crate adds no catalog of its own.
    captured.check_catalog("[]").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connect_call_is_named_after_its_method() {
    let captured = testing::capture();
    let base = serve(Router::new().route("/shop.Orders/List", post(|| async { "{}" }))).await;

    Client::new()
        .post(format!("{base}/shop.Orders/List"))
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1")
        .header("x-request-id", "req-1")
        .send()
        .await
        .unwrap();

    let span = captured.span("shop.Orders/List").unwrap();
    assert_eq!(
        attribute(&span, "rpc.system").as_deref(),
        Some("connect_rpc")
    );
    assert_eq!(
        attribute(&span, "sisa.request_id").as_deref(),
        Some("req-1")
    );
    assert_eq!(span.status, Status::Unset);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_id_is_kept_only_when_it_is_short_and_printable() {
    let captured = testing::capture();
    let ok = || async { "{}" };
    let base = serve(
        Router::new()
            .route("/request-id/kept", get(ok))
            .route("/request-id/longest", get(ok))
            .route("/request-id/too-long", get(ok))
            .route("/request-id/spaced", get(ok))
            .route("/request-id/empty", get(ok)),
    )
    .await;
    let longest = "a".repeat(128);
    let too_long = "a".repeat(129);
    let calls = [
        ("kept", "req-1"),
        ("longest", longest.as_str()),
        ("too-long", too_long.as_str()),
        ("spaced", "req 1"),
        ("empty", ""),
    ];
    for (path, id) in calls {
        Client::new()
            .get(format!("{base}/request-id/{path}"))
            .header("x-request-id", id)
            .send()
            .await
            .unwrap();
    }

    let request_id = |path: &str| {
        let span = captured.span(&format!("GET /request-id/{path}")).unwrap();
        attribute(&span, "sisa.request_id")
    };
    assert_eq!(request_id("kept").as_deref(), Some("req-1"));
    assert_eq!(request_id("longest"), Some(longest));
    assert_eq!(request_id("too-long"), None);
    assert_eq!(request_id("spaced"), None);
    assert_eq!(request_id("empty"), None);
}

#[tokio::test]
async fn a_transport_failure_keeps_the_original_url_only_in_the_returned_error() {
    let captured = testing::capture();
    // Hold the listener open without responding so the request times out.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/orders", listener.local_addr().unwrap());
    let client = ClientBuilder::new(Client::builder().no_proxy().build().unwrap())
        .with(TracingMiddleware::default())
        .build();

    let error = client
        .put(format!("{url}?token=query-canary"))
        .timeout(std::time::Duration::from_millis(100))
        .send()
        .await
        .unwrap_err();

    assert!(error.is_timeout());
    assert_eq!(error.url().unwrap().query(), Some("token=query-canary"));
    let span = captured.span("PUT").unwrap();
    assert_eq!(attribute(&span, "url.full"), Some(url));
    assert!(matches!(span.status, Status::Error { .. }));
    assert_eq!(attribute(&span, "error.type").as_deref(), Some("_OTHER"));
    assert!(!format!("{span:?}").contains("query-canary"));
}
