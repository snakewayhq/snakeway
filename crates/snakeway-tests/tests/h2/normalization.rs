use super::{
    H2_TIMEOUT, PROTOCOL_ERROR, RawEnd, echo_lines, raw_post, read_until_end, start_h2_proxy,
    upstream_service,
};
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::RawH2;
use snakeway_tests::harness::upstream::{
    CountingUpstream, start_h2_tls_upstream, start_http_upstream_that_echoes,
};

/// Sends a raw POST with one extra header and returns how the server ended
/// the exchange and how many connections the upstream saw.
fn raw_post_with_header(name: &str, value: &str) -> (RawEnd, u64) {
    let upstream = CountingUpstream::start(H2_TIMEOUT);
    let srv = start_h2_proxy(upstream_service(upstream.port(), false), None);
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let authority = srv.https_addr().to_string();
    let mut headers = raw_post(&authority, "/api");
    headers.push((name, value));
    raw.send_headers(1, &headers, true);
    let end = read_until_end(&mut raw);
    (end, upstream.connections())
}

/// A GET with `te: trailers` over HTTP/2 through the proxy.
fn te_trailers_request(authority: &str, path: &str) -> http::Request<()> {
    http::Request::builder()
        .uri(format!("https://{authority}{path}"))
        .header("te", "trailers")
        .body(())
        .expect("the request must build")
}

/// An uppercase header name is a connection error. The proxy sends GOAWAY
/// with PROTOCOL_ERROR before it processes any stream, and never connects to
/// the upstream. This pins Pingora behavior through Snakeway config.
#[test]
fn uppercase_header_name_gets_a_protocol_error_goaway() {
    // Arrange
    let header = ("X-Upper", "1");

    // Act
    let (end, connections) = raw_post_with_header(header.0, header.1);

    // Assert
    assert_eq!(
        end,
        RawEnd::GoAway {
            last_stream_id: 0,
            error_code: PROTOCOL_ERROR
        }
    );
    assert_eq!(connections, 0);
}

/// Transfer-Encoding is a connection-specific header that HTTP/2 forbids.
/// The Pingora codec resets the stream with PROTOCOL_ERROR before Snakeway
/// normalization runs, and the proxy never connects to the upstream. This
/// pins Pingora behavior through Snakeway config.
#[test]
fn transfer_encoding_on_h2_gets_a_protocol_error_stream_reset() {
    // Arrange
    let header = ("transfer-encoding", "chunked");

    // Act
    let (end, connections) = raw_post_with_header(header.0, header.1);

    // Assert
    assert_eq!(
        end,
        RawEnd::StreamReset {
            stream_id: 1,
            error_code: PROTOCOL_ERROR
        }
    );
    assert_eq!(connections, 0);
}

/// `te: trailers` is the one TE value HTTP/2 allows. TE is hop-by-hop in
/// HTTP/1.1, so the proxy removes it before it forwards the request to an
/// HTTP/1.1 upstream, as it does for an HTTP/1.1 client.
#[test]
fn te_trailers_is_not_forwarded_to_an_h1_upstream() {
    // Arrange
    let srv = start_h2_proxy(
        upstream_service(start_http_upstream_that_echoes(), false),
        None,
    );
    let client = H2Client::connect(srv.https_addr());
    let stream = client.request(te_trailers_request(srv.https_addr(), "/api"), true);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");

    // Act
    let echo: serde_json::Value =
        serde_json::from_slice(&stream.body(H2_TIMEOUT)).expect("the echo must be JSON");

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    let names = echo["headers"]
        .as_array()
        .expect("the echo must list headers")
        .iter()
        .map(|pair| pair[0].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["host".to_string()]);
}

/// `te: trailers` reaches an HTTP/2 upstream, because gRPC servers require
/// it on every call.
#[test]
fn te_trailers_is_forwarded_to_an_h2_upstream() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    let client = H2Client::connect(srv.https_addr());
    let stream = client.request(te_trailers_request(srv.https_addr(), "/echo"), true);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");

    // Act
    let lines = echo_lines(&stream.body(H2_TIMEOUT));

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(&lines[4..], ["te: trailers".to_string()]);
}
