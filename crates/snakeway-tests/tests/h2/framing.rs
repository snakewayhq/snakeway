use super::{
    H2_TIMEOUT, PROTOCOL_ERROR, RawEnd, raw_post, read_until_end, start_h2_proxy, upstream_service,
};
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::RawH2;
use snakeway_tests::harness::upstream::{CountingUpstream, start_http_upstream_that_echoes};

const BODY: &[u8] = b"framed request body";

/// The echo upstream's view of one forwarded request.
struct Forwarded {
    headers: Vec<(String, String)>,
    body: String,
}

impl Forwarded {
    fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// Sends a POST with [`BODY`] over HTTP/2 to the h1 echo upstream, with or
/// without a Content-Length header, and returns what the upstream received.
fn forward_body(content_length: bool) -> Forwarded {
    let srv = start_h2_proxy(
        upstream_service(start_http_upstream_that_echoes(), false),
        None,
    );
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
    let echo: serde_json::Value =
        serde_json::from_slice(&stream.body(H2_TIMEOUT)).expect("the echo must be JSON");
    Forwarded {
        headers: echo["headers"]
            .as_array()
            .expect("the echo must list headers")
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap_or_default().to_string(),
                    pair[1].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
        body: echo["body"].as_str().unwrap_or_default().to_string(),
    }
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
    assert_eq!(forwarded.header("content-length"), vec!["19"]);
    assert!(forwarded.header("transfer-encoding").is_empty());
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
    assert_eq!(forwarded.header("transfer-encoding"), vec!["chunked"]);
    assert!(forwarded.header("content-length").is_empty());
    assert_eq!(forwarded.body.as_bytes(), BODY);
}

/// An HTTP/2 request that carries both Content-Length and Transfer-Encoding
/// gets a PROTOCOL_ERROR stream reset, and the proxy never connects to the
/// upstream.
#[test]
fn h2_request_with_content_length_and_transfer_encoding_is_rejected() {
    // Arrange
    let upstream = CountingUpstream::start(H2_TIMEOUT);
    let srv = start_h2_proxy(upstream_service(upstream.port(), false), None);
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let authority = srv.https_addr().to_string();
    let mut headers = raw_post(&authority, "/echo");
    headers.extend([("content-length", "5"), ("transfer-encoding", "chunked")]);
    raw.send_headers(1, &headers, false);
    raw.send_data(1, b"hello", true);

    // Act
    let end = read_until_end(&mut raw);

    // Assert
    assert_eq!(
        end,
        RawEnd::StreamReset {
            stream_id: 1,
            error_code: PROTOCOL_ERROR
        }
    );
    assert_eq!(upstream.connections(), 0);
}
