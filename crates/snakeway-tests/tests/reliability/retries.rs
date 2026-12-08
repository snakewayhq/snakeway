use super::{EXCHANGE_TIMEOUT, ONE_FAILURE_UNHEALTHY, settled_counters};
use confval::source::Located;
use snakeway::testing_api::conf::types::{HealthCheckSpec, ServiceRouteSpec, ServiceSpec};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::h2_over_tls::send_h2_request;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::upstream::start_h2_tls_upstream;

const REFUSE_PATH: &str = "/refuse";

/// A service that routes [`REFUSE_PATH`] to one TLS upstream on `port`,
/// with a health check threshold of one.
fn refusing_service(port: u16) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached("refusing".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached(REFUSE_PATH.to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(ConfigBuilder::make_tcp_upstream(
            port as i64,
            true,
        ))],
        health_check: Some(Located::detached(HealthCheckSpec {
            enable: Located::detached(true),
            failure_threshold: Located::detached(1),
            unhealthy_cooldown_seconds: Located::detached(60),
        })),
        ..Default::default()
    }
}

/// An h2 upstream that refuses a stream lets Pingora retry the request on
/// a new stream. The refused attempt is an upstream failure, so the health
/// check removes the upstream before the retry selects it again.
#[test]
fn refused_h2_stream_records_an_upstream_failure_before_the_retry() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_custom_h2_tls_ingress(vec![refusing_service(upstream.port())])
        .with_admin_ingress()
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let request = http::Request::builder()
        .uri(format!("https://{}{REFUSE_PATH}", srv.https_addr()))
        .body(())
        .expect("the request must build");

    // Act
    let outcome = send_h2_request(srv.https_addr(), request, true);

    // Assert
    assert!(
        outcome
            .as_ref()
            .is_ok_and(|status| status.is_server_error()),
        "the client must receive a 5xx: {outcome:?}"
    );
    assert_eq!(
        settled_counters(&srv, upstream.port(), 1, EXCHANGE_TIMEOUT),
        ONE_FAILURE_UNHEALTHY
    );
    assert_eq!(upstream.streams_refused(), 1);
}
