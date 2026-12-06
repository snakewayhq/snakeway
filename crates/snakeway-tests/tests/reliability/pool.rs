use super::{
    EXCHANGE_TIMEOUT, FAULT_PATH, UpstreamStatus, exchange, fault_and_healthy_config, get_request,
    service, settled_counters,
};
use confval::source::Located;
use snakeway::testing_api::conf::types::UpstreamSettingsSpec;
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::Exchange;
use snakeway_tests::harness::upstream::{
    CountingUpstream, KillIdleUpstream, start_kill_idle_upstream,
};
use std::time::Duration;

const POOL_SIZE: i64 = 2;

/// The request lines the kill idle upstream serves for [`kill_between`].
const SERVED_ONCE_EACH: [&str; 2] = ["GET /api/one HTTP/1.1", "GET /api/two HTTP/1.1"];

fn pool_settings() -> UpstreamSettingsSpec {
    UpstreamSettingsSpec {
        connection_pool_size: Some(Located::detached(POOL_SIZE)),
        ..Default::default()
    }
}

/// Sends one request, kills the pooled upstream connection, and sends a
/// second request, which the proxy writes to the killed connection.
fn kill_between(srv: &TestServer, upstream: &KillIdleUpstream) -> (Exchange, Exchange) {
    let first = exchange(srv.port(), get_request("/api/one"), EXCHANGE_TIMEOUT);
    upstream.kill_open_connections();
    let second = exchange(srv.port(), get_request("/api/two"), EXCHANGE_TIMEOUT);
    (first, second)
}

/// Sequential requests from separate client connections reuse one pooled
/// upstream connection.
#[test]
fn sequential_requests_reuse_one_pooled_upstream_connection() {
    // Arrange
    let counting = CountingUpstream::start(Duration::from_millis(300));
    let mut cfg = fault_and_healthy_config(counting.port())
        .with_upstream_settings(pool_settings())
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act
    let statuses: Vec<Option<u16>> = (0..3)
        .map(|index| {
            exchange(
                srv.port(),
                get_request(&format!("{FAULT_PATH}/{index}")),
                EXCHANGE_TIMEOUT,
            )
            .status()
        })
        .collect();

    // Assert
    assert_eq!(statuses, vec![Some(200); 3]);
    assert_eq!(counting.requests(), 3);
    assert_eq!(
        counting.connections(),
        1,
        "the three requests must share one pooled upstream connection"
    );
}

/// A pooled connection that the upstream closes after the proxy wrote the
/// next request to it is retried on a new connection. The client receives
/// both 200 responses, and the upstream serves each logical request exactly
/// once. The failed attempt is counted as a request, and only the two real
/// responses are counted as successes. This pins Pingora's reuse retry
/// through Snakeway config, with health checks off.
#[test]
fn stale_pooled_connection_is_retried_on_a_new_connection() {
    // Arrange
    let upstream = start_kill_idle_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_custom_ingress(vec![service("fault", FAULT_PATH, upstream.port)])
        .with_upstream_settings(pool_settings())
        .with_admin_ingress()
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act
    let (first, second) = kill_between(&srv, &upstream);

    // Assert
    assert_eq!(first.status(), Some(200));
    assert_eq!(second.status(), Some(200));
    assert_eq!(upstream.served_request_lines(), SERVED_ONCE_EACH);
    assert_eq!(upstream.connections(), 2);
    let counters = settled_counters(&srv, upstream.port, 3, EXCHANGE_TIMEOUT);
    assert_eq!(counters.total, 3, "two requests and one retried attempt");
    assert_eq!(
        counters.successes, 2,
        "only real responses count as successes"
    );
}

/// A stale pooled connection is a retryable event and not an upstream
/// failure. With health checks on and a threshold of one, the retry still
/// reaches the healthy upstream, and the failed attempt records no outcome
/// against it.
#[test]
fn stale_pooled_connection_does_not_mark_the_upstream_unhealthy() {
    // Arrange
    let upstream = start_kill_idle_upstream();
    let mut cfg = fault_and_healthy_config(upstream.port)
        .with_upstream_settings(pool_settings())
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act
    let (first, second) = kill_between(&srv, &upstream);

    // Assert
    assert_eq!(first.status(), Some(200));
    assert_eq!(
        second.status(),
        Some(200),
        "the retry must reach the upstream; got: {:?}",
        second.outcome
    );
    assert_eq!(upstream.served_request_lines(), SERVED_ONCE_EACH);
    assert_eq!(
        settled_counters(&srv, upstream.port, 3, EXCHANGE_TIMEOUT),
        UpstreamStatus {
            active: 0,
            total: 3,
            successes: 2,
            failures: 0,
            healthy: true,
        }
    );
}

/// Pingora does not retry a POST that fails on a stale pooled connection, so
/// the client receives 502. The upstream closed an idle connection, which is
/// not an upstream fault, so the failed attempt records no outcome and the
/// upstream stays healthy.
#[test]
fn post_on_a_stale_pooled_connection_does_not_mark_the_upstream_unhealthy() {
    // Arrange
    let upstream = start_kill_idle_upstream();
    let mut cfg = fault_and_healthy_config(upstream.port)
        .with_upstream_settings(pool_settings())
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let first = exchange(srv.port(), get_request("/api/one"), EXCHANGE_TIMEOUT);
    upstream.kill_open_connections();
    let post =
        format!("POST /api/two HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\nContent-Length: 2\r\n\r\nhi")
            .into_bytes();

    // Act
    let second = exchange(srv.port(), post, EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(first.status(), Some(200));
    assert_eq!(second.status(), Some(502));
    assert_eq!(upstream.served_request_lines(), ["GET /api/one HTTP/1.1"]);
    assert_eq!(
        settled_counters(&srv, upstream.port, 2, EXCHANGE_TIMEOUT),
        UpstreamStatus {
            active: 0,
            total: 2,
            successes: 1,
            failures: 0,
            healthy: true,
        }
    );
}
