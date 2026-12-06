use super::{EXCHANGE_TIMEOUT, body_after_head, exchange, response_header_values};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::Exchange;
use snakeway_tests::harness::server::{free_port, wait_for_listener};
use snakeway_tests::harness::upstream::start_http_upstream;

const PATH_AND_QUERY: &str = "/api/items?page=2&sort=name";

/// Starts a TLS listener with a redirect listener that answers with
/// `status`, sends one request to the redirect listener, and returns the
/// exchange and the Location the response must carry.
fn redirect_exchange(status: u16) -> (Exchange, String) {
    let redirect_port = free_port();
    let service = ConfigBuilder::make_single_upstream_service_spec(start_http_upstream() as i64);
    let mut cfg = ConfigBuilder::default()
        .with_custom_tls_ingress(vec![service])
        .with_redirect_on_last_bind(redirect_port, status)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    wait_for_listener(&format!("{TEST_HOST}:{redirect_port}"));
    let tls_port = srv
        .https_addr()
        .rsplit_once(':')
        .map(|(_, port)| port.to_string())
        .expect("the TLS listener address must carry a port");
    let request =
        format!("GET {PATH_AND_QUERY} HTTP/1.1\r\nHost: {TEST_HOST}\r\n\r\n").into_bytes();
    let response = exchange(redirect_port, request, EXCHANGE_TIMEOUT);
    (
        response,
        format!("https://127.0.0.1:{tls_port}{PATH_AND_QUERY}"),
    )
}

/// Asserts that `response` is a redirect with `status` to `location`, with
/// no body, and that the listener closed the connection after it.
fn assert_redirect(response: &Exchange, status: u16, location: &str) {
    assert_eq!(response.status(), Some(status));
    assert_eq!(
        response_header_values(response, "location"),
        vec![location.to_string()]
    );
    assert_eq!(
        response_header_values(response, "connection"),
        vec!["close".to_string()]
    );
    assert!(body_after_head(response).is_empty());
    assert!(response.closed_after_response);
}

/// The redirect listener answers with the configured 308 status and a
/// Location that points at the HTTPS listener with the request's path and
/// query unchanged. The response has no body, and the listener closes the
/// connection after it.
#[test]
fn redirect_listener_preserves_the_path_and_query() {
    // Arrange
    let status = 308;

    // Act
    let (response, location) = redirect_exchange(status);

    // Assert
    assert_redirect(&response, status, &location);
}

/// The redirect listener answers with the configured status, so a 301
/// listener does not answer with a fixed default.
#[test]
fn redirect_listener_answers_with_the_configured_301_status() {
    // Arrange
    let status = 301;

    // Act
    let (response, location) = redirect_exchange(status);

    // Assert
    assert_redirect(&response, status, &location);
}
