use super::{replay_fixture_exchange, replay_normalized_on};
use snakeway_tests::conf::minimal_http_runtime_config;
use snakeway_tests::harness::TestServer;

/// Host header edge case.
///
/// A Host header with an explicit port (e.g. `snakeway.test:8080`) is
/// accepted: the router extracts only the hostname for route matching and
/// ignores the port component.
#[test]
fn host_with_port_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("security/host_with_port.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "Host header with port should be accepted and proxied; got: {:?}",
        exchange.outcome
    );
}

/// Host header edge case.
///
/// A request whose Host header does not match any configured route receives
/// a 404. The proxy must not fall through to a default service or forward
/// the request to an arbitrary upstream.
#[test]
fn unknown_host_should_return_404() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("security/unknown_host.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(404),
        "unknown host should produce a 404 response; got: {:?}",
        exchange.outcome
    );
}

/// Request line limits.
///
/// An extremely long request URI (65 KB path) is accepted by Pingora's HTTP
/// parser and routed normally, because the path still matches the `/api`
/// prefix. This pins Pingora behavior through Snakeway config. The
/// forwarded request line is pinned through the echo upstream: it starts
/// with `GET /api/` and arrives untruncated.
#[test]
fn long_request_uri_is_proxied() {
    // Arrange
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_that_echoes_request_line_with_config(&mut cfg);

    // Act
    let exchange = replay_normalized_on("security/oversized_request_line.http", srv.port());

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "a long request URI within Pingora's limit is proxied; got: {:?}",
        exchange.outcome
    );
    let body = String::from_utf8_lossy(&exchange.raw);
    let request_line = body.lines().last().unwrap_or_default();
    assert!(
        request_line.starts_with("GET /api/"),
        "the forwarded request line must keep the route prefix; upstream saw: {request_line}"
    );
    assert!(
        request_line.ends_with(" HTTP/1.1") && request_line.len() > 60_000,
        "the forwarded request line must arrive untruncated ({} bytes)",
        request_line.len()
    );
}

/// Absolute URI and Host header conflict (open relay prevention).
///
/// When a request uses absolute-form with an authority that differs from
/// the Host header (e.g. `GET http://attacker.com/evil` with
/// `Host: snakeway.test`), the proxy must not forward the request to the
/// attacker's host. The proxy rejects the request with 400. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn absolute_uri_with_host_conflict_should_not_proxy_to_external() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("security/absolute_uri_host_conflict.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "absolute URI targeting an external host must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}
