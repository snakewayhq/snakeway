use super::{
    ForwardedRequest, H2_TIMEOUT, echo_lines, post_pseudo_headers, start_h2_proxy, upstream_service,
};
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{RawH2, ServerEnding};
use snakeway_tests::harness::upstream::{
    CountingUpstream, start_h2_tls_upstream, start_http_upstream_that_echoes,
};

/// Sends a raw POST with one extra header and returns how the server ended
/// the exchange and how many connections the upstream saw.
fn post_with_extra_header(name: &str, value: &str) -> (ServerEnding, u64) {
    let upstream = CountingUpstream::start(H2_TIMEOUT);
    let srv = start_h2_proxy(upstream_service(upstream.port(), false));
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let authority = srv.https_addr().to_string();
    let mut headers = post_pseudo_headers(&authority, "/api");
    headers.push((name, value));
    raw.send_headers(1, &headers, true);
    let end = raw.read_until_server_ends();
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
    let (end, connections) = post_with_extra_header(header.0, header.1);

    // Assert
    assert_eq!(
        end,
        ServerEnding::GoAway {
            last_stream_id: 0,
            reason: h2::Reason::PROTOCOL_ERROR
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
    let (end, connections) = post_with_extra_header(header.0, header.1);

    // Assert
    assert_eq!(
        end,
        ServerEnding::StreamReset {
            stream_id: 1,
            reason: h2::Reason::PROTOCOL_ERROR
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
    let srv = start_h2_proxy(upstream_service(start_http_upstream_that_echoes(), false));
    let client = H2Client::connect(srv.https_addr());
    let stream = client.request(te_trailers_request(srv.https_addr(), "/api"), true);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");

    // Act
    let forwarded = ForwardedRequest::from_echo(&stream.body(H2_TIMEOUT));

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(forwarded.header_names(), vec!["host"]);
}

/// `te: trailers` reaches an HTTP/2 upstream, because gRPC servers require
/// it on every call.
#[test]
fn te_trailers_is_forwarded_to_an_h2_upstream() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true));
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

/// `trailer` is an end-to-end field (RFC 9110 section 6.6.2), not one of the
/// connection-specific fields HTTP/2 forbids, so the proxy forwards it.
#[test]
fn trailer_request_header_reaches_an_h1_upstream() {
    // Arrange
    let srv = start_h2_proxy(upstream_service(start_http_upstream_that_echoes(), false));
    let client = H2Client::connect(srv.https_addr());
    let request = http::Request::builder()
        .uri(format!("https://{}/api", srv.https_addr()))
        .header("trailer", "x-checksum")
        .body(())
        .expect("the request must build");
    let stream = client.request(request, true);

    // Act
    let head = stream.response(H2_TIMEOUT);

    // Assert
    let (status, _) = head.expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    let forwarded = ForwardedRequest::from_echo(&stream.body(H2_TIMEOUT));
    assert_eq!(forwarded.header_values("trailer"), vec!["x-checksum"]);
}

/// Two `te: trailers` fields fold to one value, because the HTTP/2 client
/// toward the upstream accepts TE only when its value is exactly `trailers`.
#[test]
fn duplicate_te_trailers_reaches_an_h2_upstream_once() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true));
    let client = H2Client::connect(srv.https_addr());
    let request = http::Request::builder()
        .uri(format!("https://{}/echo", srv.https_addr()))
        .header("te", "trailers")
        .header("te", "trailers")
        .body(())
        .expect("the request must build");
    let stream = client.request(request, true);

    // Act
    let head = stream.response(H2_TIMEOUT);

    // Assert
    let (status, _) = head.expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    let lines = echo_lines(&stream.body(H2_TIMEOUT));
    assert_eq!(&lines[4..], ["te: trailers".to_string()]);
}
