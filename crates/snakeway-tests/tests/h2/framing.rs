use super::{ForwardedRequest, H2_TIMEOUT, post_pseudo_headers, start_h2_proxy, upstream_service};
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{RawH2, ServerEnding};
use snakeway_tests::harness::upstream::{CountingUpstream, start_http_upstream_that_echoes};

const BODY: &[u8] = b"framed request body";

/// Sends a POST with [`BODY`] over HTTP/2 to the h1 echo upstream, with or
/// without a Content-Length header, and returns what the upstream received.
fn forward_body(content_length: bool) -> ForwardedRequest {
    let srv = start_h2_proxy(upstream_service(start_http_upstream_that_echoes(), false));
    let client = H2Client::connect(srv.https_addr());
    let mut request = http::Request::builder()
        .method(http::Method::POST)
        .uri(format!("https://{}/echo", srv.https_addr()));
    if content_length {
        request = request.header("content-length", BODY.len().to_string());
    }
    let stream = client.request(request.body(()).expect("the request must build"), false);
    stream.send_body(BODY, true);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    ForwardedRequest::from_echo(&stream.body(H2_TIMEOUT))
}

/// An HTTP/2 request body with a known length reaches an HTTP/1.1 upstream
/// with a Content-Length header and no Transfer-Encoding.
#[test]
fn h2_body_with_a_known_length_reaches_h1_with_content_length() {
    // Arrange
    let content_length = true;

    // Act
    let forwarded = forward_body(content_length);

    // Assert
    assert_eq!(
        forwarded.header_values("content-length"),
        vec![BODY.len().to_string()]
    );
    assert!(forwarded.header_values("transfer-encoding").is_empty());
    assert_eq!(forwarded.body.as_bytes(), BODY);
}

/// An HTTP/2 request body with no declared length reaches an HTTP/1.1
/// upstream chunked, with no Content-Length header.
#[test]
fn h2_body_without_a_length_reaches_h1_chunked() {
    // Arrange
    let content_length = false;

    // Act
    let forwarded = forward_body(content_length);

    // Assert
    assert_eq!(
        forwarded.header_values("transfer-encoding"),
        vec!["chunked"]
    );
    assert!(forwarded.header_values("content-length").is_empty());
    assert_eq!(forwarded.body.as_bytes(), BODY);
}

/// An HTTP/2 request that carries both Content-Length and Transfer-Encoding
/// gets a PROTOCOL_ERROR stream reset, and the proxy never connects to the
/// upstream. This pins Pingora behavior through Snakeway config.
#[test]
fn h2_request_with_content_length_and_transfer_encoding_is_rejected() {
    // Arrange
    let upstream = CountingUpstream::start(H2_TIMEOUT);
    let srv = start_h2_proxy(upstream_service(upstream.port(), false));
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let authority = srv.https_addr().to_string();
    let mut headers = post_pseudo_headers(&authority, "/echo");
    headers.extend([("content-length", "5"), ("transfer-encoding", "chunked")]);
    raw.send_headers(1, &headers, false);
    raw.send_data(1, b"hello", true);

    // Act
    let end = raw.read_until_server_ends();

    // Assert
    assert_eq!(
        end,
        ServerEnding::StreamReset {
            stream_id: 1,
            reason: h2::Reason::PROTOCOL_ERROR
        }
    );
    assert_eq!(upstream.connections(), 0);
}

/// An HTTP/2 client may split the cookie header into one field per cookie
/// (RFC 9113 section 8.2.3). The fields reach an HTTP/1.1 upstream as one
/// cookie header joined with "; ", so a cookie parser sees every cookie.
#[test]
fn split_h2_cookie_fields_reach_h1_joined_with_a_semicolon() {
    // Arrange
    let srv = start_h2_proxy(upstream_service(start_http_upstream_that_echoes(), false));
    let client = H2Client::connect(srv.https_addr());
    let request = http::Request::builder()
        .uri(format!("https://{}/echo", srv.https_addr()))
        .header("cookie", "a=1")
        .header("cookie", "b=2")
        .body(())
        .expect("the request must build");
    let stream = client.request(request, true);

    // Act
    let head = stream.response(H2_TIMEOUT);

    // Assert
    let (status, _) = head.expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    let forwarded = ForwardedRequest::from_echo(&stream.body(H2_TIMEOUT));
    assert_eq!(forwarded.header_values("cookie"), vec!["a=1; b=2"]);
}
