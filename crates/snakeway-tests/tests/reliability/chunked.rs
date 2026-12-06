use super::{
    EXCHANGE_TIMEOUT, FAULT_PATH, NO_OUTCOME, ONE_SUCCESS, body_after_head, exchange, get_request,
    response_header_values, settled_counters, start_fault_and_healthy_proxy,
};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::{Exchange, Outcome, ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::upstream::{
    CaptureUpstream, start_chunked_capture_upstream, start_chunked_response_with_trailers_upstream,
};

/// The request head the capture upstream receives for [`chunked_post`].
const FORWARDED_HEAD: &str =
    "POST /api HTTP/1.1\r\nHost: snakeway.test:8080\r\nTransfer-Encoding: chunked\r\n\r\n";

/// A chunked POST to the fault path with `body` as the raw chunked body.
fn chunked_post(body: &str) -> Vec<u8> {
    format!(
        "POST {FAULT_PATH} HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\nTransfer-Encoding: chunked\r\n\r\n{body}"
    )
    .into_bytes()
}

/// Sends `plan` through a proxy in front of a capture upstream and returns
/// the exchange, the upstream, and the proxy.
fn send_through_capture(plan: WritePlan) -> (Exchange, CaptureUpstream, TestServer) {
    let capture = start_chunked_capture_upstream();
    let srv = start_fault_and_healthy_proxy(capture.port);
    let exchange = replay(
        TEST_HOST,
        srv.port(),
        &plan,
        ReadPolicy::OneResponse,
        EXCHANGE_TIMEOUT,
    );
    (exchange, capture, srv)
}

/// The raw requests the capture upstream read, as text.
fn captured_text(capture: &CaptureUpstream) -> Vec<String> {
    capture
        .captured()
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .collect()
}

/// A chunk extension is accepted. The proxy removes the extension and
/// re-chunks the body upstream. This pins Pingora behavior through Snakeway
/// config.
#[test]
fn chunk_extension_is_accepted_and_removed() {
    // Arrange
    let plan = WritePlan::single(chunked_post("5;name=value\r\nhello\r\n0\r\n\r\n"));

    // Act
    let (exchange, capture, srv) = send_through_capture(plan);

    // Assert
    assert_eq!(exchange.status(), Some(200));
    assert_eq!(
        captured_text(&capture),
        vec![format!("{FORWARDED_HEAD}5\r\nhello\r\n0\r\n\r\n")]
    );
    assert_eq!(
        settled_counters(&srv, capture.port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}

/// Request trailer fields are accepted and not forwarded. The upstream
/// receives the last chunk followed by an empty trailer section. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn request_trailers_are_accepted_and_not_forwarded() {
    // Arrange
    let plan = WritePlan::single(chunked_post("5\r\nhello\r\n0\r\nX-Trailer: v\r\n\r\n"));

    // Act
    let (exchange, capture, srv) = send_through_capture(plan);

    // Assert
    assert_eq!(exchange.status(), Some(200));
    assert_eq!(
        captured_text(&capture),
        vec![format!("{FORWARDED_HEAD}5\r\nhello\r\n0\r\n\r\n")]
    );
    assert_eq!(
        settled_counters(&srv, capture.port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}

/// A chunked body that ends without the last chunk, followed by a client
/// half close, is rejected by a close with no response. The upstream
/// receives the request head and no complete body, and no outcome is
/// recorded against it, because the client sent the bad request.
#[test]
fn missing_last_chunk_is_rejected_by_a_close() {
    // Arrange
    let plan = WritePlan::single(chunked_post("5\r\nhello\r\n")).with_half_close();

    // Act
    let (exchange, capture, srv) = send_through_capture(plan);

    // Assert
    assert_eq!(exchange.outcome, Outcome::Closed);
    assert!(
        exchange.raw.is_empty(),
        "the client must receive no response"
    );
    assert!(
        captured_text(&capture)
            .iter()
            .all(|request| !request.contains("0\r\n\r\n")),
        "the upstream must not receive a complete chunked body"
    );
    assert_eq!(
        settled_counters(&srv, capture.port, 1, EXCHANGE_TIMEOUT),
        NO_OUTCOME
    );
}

/// A chunk size line too large for any chunk is rejected with 400. The proxy
/// forwards the request head before it parses the body, so the upstream
/// receives the head and no body bytes, and no outcome is recorded against
/// it, because the client sent the bad request.
#[test]
fn oversized_chunk_size_line_is_rejected_with_400() {
    // Arrange
    let plan = WritePlan::single(chunked_post(
        "FFFFFFFFFFFFFFFFFFFFFFFF\r\nhello\r\n0\r\n\r\n",
    ));

    // Act
    let (exchange, capture, srv) = send_through_capture(plan);

    // Assert
    assert_eq!(exchange.status(), Some(400));
    assert_eq!(captured_text(&capture), vec![FORWARDED_HEAD.to_string()]);
    assert_eq!(
        settled_counters(&srv, capture.port, 1, EXCHANGE_TIMEOUT),
        NO_OUTCOME
    );
}

/// A chunked upstream response with a trailer field reaches the client with
/// the body intact and re-chunked. The proxy forwards the Trailer header and
/// removes the trailer field itself. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn chunked_upstream_response_with_trailers_passes_the_body_through() {
    // Arrange
    let upstream_port = start_chunked_response_with_trailers_upstream();
    let srv = start_fault_and_healthy_proxy(upstream_port);

    // Act
    let response = exchange(srv.port(), get_request(FAULT_PATH), EXCHANGE_TIMEOUT);

    // Assert
    assert_eq!(response.status(), Some(200));
    assert_eq!(
        response_header_values(&response, "transfer-encoding"),
        vec!["chunked".to_string()]
    );
    assert_eq!(
        response_header_values(&response, "trailer"),
        vec!["X-Summary".to_string()]
    );
    assert_eq!(body_after_head(&response), b"B\r\nhello world\r\n0\r\n\r\n");
    assert_eq!(
        settled_counters(&srv, upstream_port, 1, EXCHANGE_TIMEOUT),
        ONE_SUCCESS
    );
}
