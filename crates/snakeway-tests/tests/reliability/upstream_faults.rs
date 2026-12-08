use super::{
    EXCHANGE_TIMEOUT, FAULT_PATH, HEALTHY_PATH, ONE_FAILURE_UNHEALTHY, ONE_SUCCESS,
    body_after_head, exchange, get_request, response_header_values, settled_counters,
    start_fault_and_healthy_proxy,
};
use snakeway_tests::harness::replay::Outcome;
use snakeway_tests::harness::upstream::{
    start_conflicting_cl_te_upstream, start_duplicate_content_length_upstream,
    start_hop_by_hop_response_upstream, start_reset_mid_response_upstream,
    start_truncated_body_upstream,
};

const DECLARED_BYTES: usize = 1000;
const SENT_BYTES: usize = 10;

/// An upstream that declares a 1000 byte body, sends 10 bytes, and closes.
/// The proxy has already sent the head, so the client receives the head with
/// the declared length and the 10 bytes, and then the proxy closes the
/// connection. The proxy records the request as a failure, and a request on
/// a fresh connection is served.
#[test]
fn truncated_upstream_body_reaches_the_client_short_and_then_closes() {
    // Arrange
    let fault_port = start_truncated_body_upstream(DECLARED_BYTES, SENT_BYTES);
    let srv = start_fault_and_healthy_proxy(fault_port);

    // Act
    let truncated = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(truncated.outcome, Outcome::Closed);
    assert!(String::from_utf8_lossy(&truncated.raw).starts_with("HTTP/1.1 200 OK\r\n"));
    assert_eq!(
        response_header_values(&truncated, "content-length"),
        vec![DECLARED_BYTES.to_string()]
    );
    assert_eq!(
        body_after_head(&truncated),
        vec![b'X'; SENT_BYTES].as_slice()
    );
    assert_eq!(
        settled_counters(&srv, fault_port, 1, EXCHANGE_TIMEOUT),
        ONE_FAILURE_UNHEALTHY
    );
    let next = exchange(srv.port(), get_request(HEALTHY_PATH), EXCHANGE_TIMEOUT);
    assert_eq!(next.status(), Some(200));
}

/// An upstream that declares a 1000 byte body, sends 10 bytes, and resets
/// the connection. The client receives the head and at most the 10 bytes,
/// and then a close. Health accounting records the failure and marks the
/// upstream unhealthy, and a request on a fresh connection is served.
///
/// The reset can discard bytes still in flight, so the test bounds the body
/// length instead of pinning it.
#[test]
fn upstream_reset_mid_response_is_recorded_as_a_failure() {
    // Arrange
    let fault_port = start_reset_mid_response_upstream(DECLARED_BYTES, SENT_BYTES);
    let srv = start_fault_and_healthy_proxy(fault_port);

    // Act
    let reset = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(reset.outcome, Outcome::Closed);
    assert!(String::from_utf8_lossy(&reset.raw).starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(
        body_after_head(&reset).len() <= SENT_BYTES,
        "the client must not receive more than the upstream sent"
    );
    assert_eq!(
        settled_counters(&srv, fault_port, 1, EXCHANGE_TIMEOUT),
        ONE_FAILURE_UNHEALTHY
    );
    let next = exchange(srv.port(), get_request(HEALTHY_PATH), EXCHANGE_TIMEOUT);
    assert_eq!(next.status(), Some(200));
}

/// An upstream response with both Content-Length and chunked
/// Transfer-Encoding reaches the client framed by the chunked encoding
/// only. The proxy removes Content-Length, as RFC 9112 section 6.3 requires.
/// This pins Pingora behavior through Snakeway config.
#[test]
fn conflicting_response_framing_is_forwarded_as_chunked_only() {
    // Arrange
    let fault_port = start_conflicting_cl_te_upstream();
    let srv = start_fault_and_healthy_proxy(fault_port);

    // Act
    let response = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(response.status(), Some(200));
    assert!(response_header_values(&response, "content-length").is_empty());
    assert_eq!(
        response_header_values(&response, "transfer-encoding"),
        vec!["chunked".to_string()]
    );
    assert_eq!(body_after_head(&response), b"5\r\nhello\r\n0\r\n\r\n");
    assert_eq!(
        settled_counters(&srv, fault_port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}

/// An upstream response with two equal Content-Length fields reaches the
/// client with both fields and the body. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn duplicate_response_content_length_is_forwarded_unchanged() {
    // Arrange
    let fault_port = start_duplicate_content_length_upstream();
    let srv = start_fault_and_healthy_proxy(fault_port);

    // Act
    let response = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(response.status(), Some(200));
    assert_eq!(
        response_header_values(&response, "content-length"),
        vec!["5".to_string(), "5".to_string()]
    );
    assert_eq!(body_after_head(&response), b"hello");
    assert_eq!(
        settled_counters(&srv, fault_port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}

/// Hop-by-hop fields in an upstream response reach the client, except
/// Connection, which the proxy replaces with its own value. The request side
/// strips these names, and the response side does not.
#[test]
fn hop_by_hop_response_fields_are_forwarded_except_connection() {
    // Arrange
    let fault_port = start_hop_by_hop_response_upstream();
    let srv = start_fault_and_healthy_proxy(fault_port);

    // Act
    let response = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(response.status(), Some(200));
    assert_eq!(
        response_header_values(&response, "connection"),
        vec!["keep-alive".to_string()],
        "the proxy replaces the upstream's Connection: close"
    );
    for (name, value) in [
        ("keep-alive", "timeout=5"),
        ("te", "trailers"),
        ("proxy-authorization", "Basic Zm9v"),
        ("trailer", "X-Summary"),
        ("upgrade", "h2c"),
        ("proxy-authenticate", "Basic realm=\"up\""),
        ("transfer-encoding", "chunked"),
        ("x-end-to-end", "kept"),
    ] {
        assert_eq!(
            response_header_values(&response, name),
            vec![value.to_string()],
            "the response field {name} is forwarded"
        );
    }
    assert_eq!(
        settled_counters(&srv, fault_port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}
