use super::{H2_TIMEOUT, echo_lines, start_h2_proxy, upstream_service};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::upstream::start_h2_tls_upstream;

const REQUEST_BODY: &[u8] = b"end to end request body";

/// An HTTP/2 client reaches an HTTP/2 upstream through the proxy. The status,
/// a response header, and the response body arrive intact, the request body
/// reaches the upstream in full, and the upstream sees the upstream authority
/// in place of the client's.
#[test]
fn h2_request_reaches_an_h2_upstream_with_the_upstream_authority() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    let client = H2Client::connect(srv.https_addr());
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri(format!("https://{}/echo", srv.https_addr()))
        .header("x-request-marker", "e2e")
        .body(())
        .expect("the request must build");
    let stream = client.request(request, false);
    stream.send_body(REQUEST_BODY, true);

    // Act
    let head = stream.response(H2_TIMEOUT);

    // Assert
    let (status, headers) = head.expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(
        headers.get("x-upstream").map(|v| v.as_bytes()),
        Some(&b"h2"[..])
    );
    let lines = echo_lines(&stream.body(H2_TIMEOUT));
    assert_eq!(
        &lines[..4],
        [
            ":method: POST".to_string(),
            ":scheme: https".to_string(),
            format!(":authority: {TEST_HOST}:{}", upstream.port()),
            ":path: /echo".to_string(),
        ]
    );
    assert!(lines.contains(&"x-request-marker: e2e".to_string()));
    assert!(!lines.iter().any(|line| line.starts_with("host:")));
    assert_eq!(
        upstream.stream_body_bytes(),
        vec![REQUEST_BODY.len() as u64]
    );
}

/// Response trailers from an HTTP/2 upstream reach the HTTP/2 client after
/// the body.
#[test]
fn upstream_response_trailers_reach_the_h2_client() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    let client = H2Client::connect(srv.https_addr());
    let stream = client.get("/trailers", srv.https_addr());
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    let body = stream.body(H2_TIMEOUT);

    // Act
    let trailers = stream.trailers(H2_TIMEOUT);

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(&body[..], b"payload");
    let trailers = trailers.expect("the trailers must arrive");
    assert_eq!(trailers.len(), 1);
    assert_eq!(
        trailers.get("x-summary").map(|v| v.as_bytes()),
        Some(&b"done"[..])
    );
}
