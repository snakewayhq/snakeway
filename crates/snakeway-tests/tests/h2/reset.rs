use super::{H2_TIMEOUT, start_h2_proxy, upstream_service};
use snakeway_tests::harness::h2_client::{H2Client, H2Stream};
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};

/// Sends a follow-up GET on the same connection and returns its status and
/// body.
fn follow_up(client: &H2Client, authority: &str) -> (http::StatusCode, Vec<u8>) {
    let stream = client.get("/", authority);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the follow-up response head must arrive");
    (status, stream.body(H2_TIMEOUT).to_vec())
}

/// Starts the h2 upstream and a proxy in front of it, and connects a client.
fn connected() -> (H2Upstream, snakeway_tests::harness::TestServer, H2Client) {
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    let client = H2Client::connect(srv.https_addr());
    (upstream, srv, client)
}

/// A POST to the echo path whose body the client has not finished.
fn unfinished_post(client: &H2Client, authority: &str) -> H2Stream {
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri(format!("https://{authority}/echo"))
        .body(())
        .expect("the request must build");
    let stream = client.request(request, false);
    stream.send_body(b"partial", false);
    stream
}

/// A client that resets a stream before it finishes the request body makes
/// the proxy cancel the upstream stream. The proxy keeps serving, and the
/// next stream on the same connection succeeds.
#[test]
fn client_reset_mid_request_cancels_the_upstream_stream() {
    // Arrange
    let (upstream, srv, client) = connected();
    let stream = unfinished_post(&client, srv.https_addr());
    assert_eq!(upstream.wait_for_streams_accepted(1, H2_TIMEOUT), 1);

    // Act
    stream.reset(h2::Reason::CANCEL);

    // Assert
    assert_eq!(upstream.wait_for_streams_reset(1, H2_TIMEOUT), 1);
    assert_eq!(
        follow_up(&client, srv.https_addr()),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
}

/// A client that resets a stream after the response head arrives makes the
/// proxy cancel the upstream stream that is still sending. The proxy keeps
/// serving, and the next stream on the same connection succeeds.
#[test]
fn client_reset_mid_response_cancels_the_upstream_stream() {
    // Arrange
    let (upstream, srv, client) = connected();
    let stream = client.get("/hold", srv.https_addr());
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    assert!(upstream.wait_until_parked(1, H2_TIMEOUT));

    // Act
    stream.reset(h2::Reason::CANCEL);

    // Assert
    assert_eq!(upstream.wait_for_streams_reset(1, H2_TIMEOUT), 1);
    assert_eq!(
        follow_up(&client, srv.https_addr()),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
}
