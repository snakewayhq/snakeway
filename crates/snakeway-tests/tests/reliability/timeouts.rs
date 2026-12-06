use super::{EXCHANGE_TIMEOUT, NO_OUTCOME, exchange, get_request, settled_counters};
use confval::source::Located;
use snakeway::testing_api::conf::types::{
    EndpointSpec, ServiceRouteSpec, ServiceSpec, UpstreamSettingsSpec, UpstreamSpec,
};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::{Outcome, ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::upstream::{start_http_upstream, start_http_upstream_that_echoes};
use std::time::{Duration, Instant};

/// Pingora's default downstream read timeout, which applies while the proxy
/// waits for the rest of a request head.
const DEFAULT_DOWNSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(60);

/// A client that sends part of a request head and then stalls is cut off by
/// the default downstream read timeout, and the proxy still serves a fresh
/// connection afterwards. This pins a Pingora default that Snakeway does not
/// expose as a setting.
///
/// The test stalls once, for longer than the timeout. A client that sends
/// one byte before each read resets this per read timeout, so no test
/// asserts that a drip is cut off.
#[test]
#[ignore = "waits on the 60 second default downstream read timeout; run it with `just integration-test-slow`"]
fn full_header_stall_is_cut_off_by_the_default_timeout() {
    // Arrange
    let upstream_port = start_http_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(upstream_port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let port = srv.port();
    let partial_head = format!("GET /api HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\n").into_bytes();
    let start = Instant::now();

    // Act
    let stalled = replay(
        TEST_HOST,
        port,
        &WritePlan::single(partial_head),
        ReadPolicy::OneResponse,
        DEFAULT_DOWNSTREAM_READ_TIMEOUT * 2,
    );

    // Assert
    let elapsed = start.elapsed();
    assert_ne!(
        stalled.outcome,
        Outcome::TimedOut,
        "the proxy must end the stalled connection before twice the default timeout"
    );
    assert!(
        elapsed >= DEFAULT_DOWNSTREAM_READ_TIMEOUT - Duration::from_secs(1),
        "the proxy must wait for the default timeout before it ends the connection; took {elapsed:?}"
    );
    let fresh = exchange(port, get_request("/api"), EXCHANGE_TIMEOUT);
    assert_eq!(
        fresh.status(),
        Some(200),
        "a fresh connection must be served after the stall"
    );
}

/// A client that stalls in the middle of a body is answered with 400 once
/// `client_body_timeout_seconds` passes. The echo upstream answers only after
/// the full declared body arrives, so the client never receives an upstream
/// response for the partial request, and no outcome is recorded against the
/// upstream.
#[test]
fn body_stall_past_the_client_body_timeout_is_answered_with_400() {
    // Arrange
    let timeout = Duration::from_secs(1);
    let echo_port = start_http_upstream_that_echoes();
    let mut filter = ConfigBuilder::make_request_filter_device_spec();
    filter.client_body_timeout_seconds = Some(Located::detached(timeout.as_secs() as i64));
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(echo_port as i64)
        .with_request_filter(filter)
        .with_admin_ingress()
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let partial =
        format!("POST /api HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\nContent-Length: 10\r\n\r\nhello")
            .into_bytes();
    let start = Instant::now();

    // Act
    let stalled = exchange(srv.port(), partial, timeout * 3);

    // Assert
    let elapsed = start.elapsed();
    assert_eq!(
        stalled.status(),
        Some(400),
        "a stalled body must be answered with 400; got: {:?}",
        stalled.outcome
    );
    assert!(
        elapsed >= timeout - Duration::from_millis(100),
        "the 400 must not arrive before the body timeout; took {elapsed:?}"
    );
    assert!(
        !String::from_utf8_lossy(&stalled.raw).contains("request_line"),
        "the client must not receive a response from the upstream"
    );
    assert_eq!(
        settled_counters(&srv, echo_port, 1, EXCHANGE_TIMEOUT),
        NO_OUTCOME
    );
}

/// An upstream address that never answers a connection attempt yields 502
/// once `connection_timeout_seconds` passes.
///
/// The address is in TEST-NET-1, which no host routes. Linux drops the
/// connection attempt, so the timeout fires. macOS can refuse it at once
/// with a network unreachable error, so the lower bound applies on Linux
/// only.
#[test]
fn upstream_connect_timeout_yields_502() {
    // Arrange
    let timeout = Duration::from_secs(1);
    let unreachable = ServiceSpec {
        name: Located::detached("api".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached("/api".to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(UpstreamSpec {
            endpoint: Some(Located::detached(EndpointSpec {
                host: Located::detached("192.0.2.1".to_string()),
                port: Located::detached(80),
                tls: None,
            })),
            sock: None,
            weight: Located::detached(1),
        })],
        ..Default::default()
    };
    let mut cfg = ConfigBuilder::default()
        .with_custom_ingress(vec![unreachable])
        .with_upstream_settings(UpstreamSettingsSpec {
            connection_timeout_seconds: Some(Located::detached(timeout.as_secs() as i64)),
            ..Default::default()
        })
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let start = Instant::now();

    // Act
    let response = exchange(srv.port(), get_request("/api"), timeout * 3);

    // Assert
    let elapsed = start.elapsed();
    assert_eq!(
        response.status(),
        Some(502),
        "an upstream connect timeout must yield 502; got: {:?}",
        response.outcome
    );
    if cfg!(target_os = "linux") {
        assert!(
            elapsed >= timeout - Duration::from_millis(100),
            "the 502 must not arrive before the connect timeout; took {elapsed:?}"
        );
    }
}
