use super::{H2_TIMEOUT, start_h2_upstream_and_proxy};
use snakeway_tests::harness::h2_client::{H2Client, H2Stream};

/// Sends a GET on the same connection and returns its status and body.
fn follow_up_get(client: &H2Client, authority: &str) -> (http::StatusCode, Vec<u8>) {
    let stream = client.get("/", authority);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the follow-up response head must arrive");
    (status, stream.body(H2_TIMEOUT).to_vec())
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
/// the proxy reset the upstream stream with CANCEL. The proxy keeps serving,
/// and the next stream on the same connection succeeds. This pins Pingora
/// behavior through Snakeway config.
#[test]
fn client_reset_mid_request_cancels_the_upstream_stream() {
    // Arrange
    let (upstream, srv) = start_h2_upstream_and_proxy();
    let client = H2Client::connect(srv.https_addr());
    let stream = unfinished_post(&client, srv.https_addr());
    assert_eq!(upstream.wait_for_streams_accepted(1, H2_TIMEOUT), 1);

    // Act
    stream.reset(h2::Reason::CANCEL);

    // Assert
    assert_eq!(upstream.wait_for_streams_reset(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.reset_reasons(), vec![h2::Reason::CANCEL]);
    assert_eq!(
        follow_up_get(&client, srv.https_addr()),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.streams_failed(), 0);
}

/// A client that resets a stream after the response head arrives makes the
/// proxy reset the upstream stream that is still sending with CANCEL. The
/// proxy keeps serving, and the next stream on the same connection succeeds.
/// This pins Pingora behavior through Snakeway config.
#[test]
fn client_reset_mid_response_cancels_the_upstream_stream() {
    // Arrange
    let (upstream, srv) = start_h2_upstream_and_proxy();
    let client = H2Client::connect(srv.https_addr());
    let stream = client.get("/hold", srv.https_addr());
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(upstream.wait_for_streams_parked(1, H2_TIMEOUT), 1);

    // Act
    stream.reset(h2::Reason::CANCEL);

    // Assert
    assert_eq!(upstream.wait_for_streams_reset(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.reset_reasons(), vec![h2::Reason::CANCEL]);
    assert_eq!(
        follow_up_get(&client, srv.https_addr()),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.streams_failed(), 0);
}
