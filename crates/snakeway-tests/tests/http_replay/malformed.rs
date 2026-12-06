use super::replay_fixture_exchange;
use confval::source::Located;
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::harness::replay::{ReadPolicy, WritePlan, replay, test_host};
use snakeway_tests::harness::{TestServer, normalize_http_newlines};

/// HTTP/1.1 requires a Host header (RFC 9112 §3.2).
///
/// A request without Host is rejected during normalization with 400 Bad
/// Request. A timeout or a close must never satisfy this test.
#[test]
fn missing_host_header_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/missing_host.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "HTTP/1.1 request without Host header must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// Snakeway must only accept the HTTP versions it understands.
///
/// A request line of `GET /api HTTP/9.9` is rejected with 400. This pins
/// Pingora behavior through Snakeway config: Pingora maps an unknown
/// version to 400 rather than the 505 that RFC 9110 §2.5 suggests.
#[test]
fn invalid_http_version_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/invalid_version.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Request with unknown HTTP version must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// A Content-Length value must be a non-negative decimal integer.
///
/// `Content-Length: -1` is syntactically invalid (RFC 9110 §8.6) and is
/// rejected with 400.
#[test]
fn negative_content_length_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/negative_content_length.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Negative Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// A non-numeric Content-Length value is malformed per RFC 9110 §8.6.
///
/// `Content-Length: abc` is rejected with 400.
#[test]
fn non_numeric_content_length_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/non_numeric_content_length.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Non-numeric Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// RFC 9112 §3: a server that receives a method token that starts with
/// whitespace responds with 400 (Bad Request).
#[test]
fn leading_whitespace_before_method_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/whitespace_before_method.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Request line with leading whitespace must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// The HTTP/1.1 request-line format is
/// `method SP request-target SP HTTP-version`.
///
/// A request line without a version is rejected with 400.
#[test]
fn request_line_without_version_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("malformed/request_line_no_version.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Request line without HTTP version must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// When the declared Content-Length is larger than the actual body bytes
/// sent before the connection closes, the proxy must not forward an
/// incomplete request to the upstream.
///
/// The proxy detects the underflow when the client body timeout fires and
/// responds 400. This pins Pingora behavior through Snakeway config: the
/// body read timeout maps to 400, not 408.
#[test]
fn content_length_body_underflow_should_not_proxy_successfully() {
    // Arrange: 2-second client body timeout so the test stays fast, and an
    // upstream that reads the request before responding.
    let mut rf = ConfigBuilder::make_request_filter_device_spec();
    rf.client_body_timeout_seconds = Some(Located::detached(2));
    let mut cfg = ConfigBuilder::default()
        .with_http_ingress()
        .with_request_filter(rf)
        .build();
    let srv = TestServer::start_http_upstream_that_reads_request_with_config(&mut cfg);

    // Act: the exchange budget covers the 2 second timeout with margin, and
    // the 400 must arrive after the timeout, so the lower bound holds.
    let bytes = std::fs::read(super::fixture_path(
        "malformed/content_length_body_underflow.http",
    ))
    .expect("fixture readable");
    let plan = WritePlan::single(normalize_http_newlines(bytes));
    let start = std::time::Instant::now();
    let exchange = replay(
        test_host(),
        srv.port(),
        &plan,
        ReadPolicy::OneResponse,
        super::EXCHANGE_TIMEOUT_MAX,
    );
    let elapsed = start.elapsed();

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Request whose body is shorter than Content-Length must end in 400; got: {:?}",
        exchange.outcome
    );
    assert!(
        elapsed.as_secs_f64() >= 1.9,
        "the 400 must not arrive before the 2 second body timeout elapsed; took {elapsed:?}"
    );
}

/// Absolute-form request-target with an authority that matches the route.
///
/// Pingora strips the authority and forwards the origin-form request line.
/// The upstream sees `GET /api HTTP/1.1` and answers 200. This pins
/// Pingora behavior through Snakeway config. The test is named for what it
/// asserts: the authority is stripped, not proxied.
#[test]
fn absolute_uri_authority_is_stripped_and_proxied() {
    // Arrange
    let mut cfg = super::minimal_config();
    let srv = TestServer::start_http_upstream_that_echoes_request_line_with_config(&mut cfg);

    // Act
    let exchange = super::replay_normalized_on("malformed/absolute_uri.http", srv.port());

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "an absolute-form URI with the matching authority is proxied; got: {:?}",
        exchange.outcome
    );
    let body = String::from_utf8_lossy(&exchange.raw);
    assert!(
        body.contains("GET /api HTTP/1.1"),
        "the forwarded request line must be the stripped origin form; upstream saw: {body}"
    );
}
