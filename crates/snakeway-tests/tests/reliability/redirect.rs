use super::{EXCHANGE_TIMEOUT, body_after_head, exchange, response_header_values};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::server::{free_port, wait_for_listener};
use snakeway_tests::harness::upstream::start_http_upstream;

const REDIRECT_STATUS: u16 = 308;

/// The redirect listener answers with the configured 3xx status and a
/// Location that points at the HTTPS listener with the request's path and
/// query unchanged. The response has no body, and the listener closes the
/// connection after it.
#[test]
fn redirect_listener_preserves_the_path_and_query() {
    // Arrange
    let redirect_port = free_port();
    let service = ConfigBuilder::make_single_upstream_service_spec(start_http_upstream() as i64);
    let mut cfg = ConfigBuilder::default()
        .with_custom_tls_ingress(vec![service])
        .with_redirect_on_last_bind(redirect_port, REDIRECT_STATUS as i64)
        .build();
    let destination = cfg
        .listeners
        .iter()
        .find_map(|listener| listener.redirect.as_ref())
        .expect("the config must carry a redirect listener")
        .destination
        .clone();
    let _srv = TestServer::start_with_bound_upstreams(&mut cfg);
    wait_for_listener(&format!("{TEST_HOST}:{redirect_port}"));
    let request = format!("GET /api/items?page=2&sort=name HTTP/1.1\r\nHost: {TEST_HOST}\r\n\r\n")
        .into_bytes();

    // Act
    let response = exchange(redirect_port, request, EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(response.status(), Some(REDIRECT_STATUS));
    assert_eq!(
        response_header_values(&response, "location"),
        vec![format!("https://{destination}/api/items?page=2&sort=name")]
    );
    assert_eq!(
        response_header_values(&response, "connection"),
        vec!["close".to_string()]
    );
    assert!(body_after_head(&response).is_empty());
    assert!(response.closed_after_response);
}
