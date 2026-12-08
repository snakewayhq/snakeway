use super::{
    EXCHANGE_TIMEOUT, FAULT_PATH, NO_OUTCOME, ONE_FAILURE_UNHEALTHY, ONE_SUCCESS, exchange,
    get_request, settled_counters, start_fault_and_healthy_proxy,
};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::slow_client::{abort_mid_request, abort_mid_response};
use snakeway_tests::harness::upstream::{
    start_http_upstream_that_echoes, start_http_upstream_that_hangs,
    start_http_upstream_with_large_response,
};
use std::time::Duration;

/// A response large enough that the proxy is still streaming it when the
/// client drops the connection.
const LARGE_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// How long a client waits for a response before it closes the connection.
const CLIENT_PATIENCE: Duration = Duration::from_millis(500);

/// A client that drops the connection in the middle of its request body
/// leaves the upstream healthy, with neither a success nor a failure
/// recorded for the aborted request. The upstream never answered, so a
/// success would be a phantom success, and the upstream did nothing wrong,
/// so a failure would let any client remove a healthy upstream from
/// rotation. The next request is served.
#[test]
fn client_abort_mid_request_records_no_outcome_for_the_upstream() {
    // Arrange
    let echo_port = start_http_upstream_that_echoes();
    let srv = start_fault_and_healthy_proxy(echo_port);
    let partial = format!(
        "POST {FAULT_PATH} HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\nContent-Length: 100\r\n\r\n0123456789"
    )
    .into_bytes();

    // Act
    abort_mid_request(TEST_HOST, srv.port(), partial);

    // Assert
    assert_eq!(
        settled_counters(&srv, echo_port, 1, EXCHANGE_TIMEOUT),
        NO_OUTCOME,
        "a client abort must not record an outcome against the upstream"
    );
    let next = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);
    assert_eq!(next.status(), Some(200));
}

/// A client that drops the connection while the proxy streams a response
/// leaves the upstream healthy with one success recorded. The upstream sent
/// a complete 200 response, so the success is real. The next request is
/// served.
#[test]
fn client_abort_mid_response_records_the_upstream_success() {
    // Arrange
    let upstream_port = start_http_upstream_with_large_response(LARGE_RESPONSE_BYTES);
    let srv = start_fault_and_healthy_proxy(upstream_port);

    // Act
    abort_mid_response(TEST_HOST, srv.port(), &get_request(FAULT_PATH), 512);

    // Assert
    assert_eq!(
        settled_counters(&srv, upstream_port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
    let next = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);
    assert_eq!(next.status(), Some(200));
}

/// A client that sent its full request and then stops waiting on an
/// upstream that never answers records a failure against the upstream.
/// The upstream received the whole request and did not answer, so a client
/// that gives up first must not hide a hung upstream from the health check.
#[test]
fn client_that_stops_waiting_on_a_hung_upstream_records_an_upstream_failure() {
    // Arrange
    let hung_port = start_http_upstream_that_hangs();
    let srv = start_fault_and_healthy_proxy(hung_port);

    // Act
    let abandoned = exchange(srv.port(), get_request(FAULT_PATH), CLIENT_PATIENCE);

    // Assert
    assert_eq!(abandoned.status(), None);
    assert_eq!(
        settled_counters(&srv, hung_port, 1, EXCHANGE_TIMEOUT),
        ONE_FAILURE_UNHEALTHY
    );
}
