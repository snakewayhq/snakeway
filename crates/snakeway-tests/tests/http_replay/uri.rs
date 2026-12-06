use super::{replay_fixture_exchange, replay_fixture_with_request_line_echo};
use snakeway_tests::constants::{FIXTURES_HTTP_DIR, HTTP_REPLAY_OK_RESPONSE};
use snakeway_tests::harness::TestServer;

/// Percent-encoded characters in the path must be forwarded intact.
///
/// RFC 3986 §2.1 defines percent-encoding as a way to include characters
/// that would otherwise be interpreted as delimiters.  A proxy must not
/// decode-then-re-encode the path, which would change the semantics of
/// encoded slashes (%2F) and spaces (%20).
#[test]
fn encoded_path_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let resp = replay_fixture_with_request_line_echo("uri/encoded_path.http");

    // Assert
    assert!(
        resp.contains(HTTP_REPLAY_OK_RESPONSE),
        "Path with percent-encoded characters should be proxied; got: {resp}"
    );
    assert!(
        resp.contains("GET /api/%2Ftest%20resource HTTP/1.1"),
        "Upstream must receive the percent-encoded path intact; upstream saw: {resp}"
    );
}

/// Query strings are a fundamental part of REST API URLs.
///
/// A proxy must forward the full query string without truncation,
/// double-encoding, or stripping of parameters.  This fixture exercises
/// `+` encoding for spaces and multiple parameters.  The upstream echoes
/// the request line it received, so the assertion covers what the proxy
/// forwarded rather than only the response status.
#[test]
fn query_string_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let resp = replay_fixture_with_request_line_echo("uri/query_string.http");

    // Assert
    assert!(
        resp.contains(HTTP_REPLAY_OK_RESPONSE),
        "Request with query string should be proxied; got: {resp}"
    );
    assert!(
        resp.contains("GET /api?action=search&q=hello+world&page=1&limit=50"),
        "Upstream must receive the full query string in the request line; upstream saw: {resp}"
    );
}

/// An empty query string (`/api?`) is syntactically valid per RFC 3986.
///
/// Snakeway canonicalizes an empty query away during normalization, so the
/// upstream receives the bare path with no trailing `?`.  This test pins
/// that decision.
#[test]
fn empty_query_string_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let resp = replay_fixture_with_request_line_echo("uri/empty_query_string.http");

    // Assert
    assert!(
        resp.contains(HTTP_REPLAY_OK_RESPONSE),
        "Request with empty query string (trailing ?) should be proxied; got: {resp}"
    );
    assert!(
        resp.contains("GET /api HTTP/1.1"),
        "An empty query is canonicalized away, so the upstream must receive the bare path; upstream saw: {resp}"
    );
}

/// A query string approaching 2 KB tests the proxy's URL length handling.
///
/// Proxies often impose limits on URL length; this verifies that a
/// realistic but long query string is forwarded rather than silently
/// truncated or rejected without a meaningful error.  The expected request
/// line is read from the fixture itself so the assertion tracks the
/// fixture content.
#[test]
fn long_query_string_should_proxy() {
    // Arrange
    let fixture =
        std::fs::read_to_string(format!("{FIXTURES_HTTP_DIR}/uri/long_query_string.http"))
            .expect("fixture should be readable");
    let request_line = fixture
        .lines()
        .next()
        .expect("fixture should have a request line");

    // Act
    let resp = replay_fixture_with_request_line_echo("uri/long_query_string.http");

    // Assert
    assert!(
        resp.contains(HTTP_REPLAY_OK_RESPONSE),
        "Request with a long query string should be proxied; got: {resp}"
    );
    assert!(
        resp.contains(request_line),
        "Upstream must receive the long query string untruncated; upstream saw: {resp}"
    );
}

/// Paths containing dot-segments (`..`) are normalized before forwarding.
///
/// RFC 3986 §5.2.4 specifies that dot-segments must be removed during
/// resolution. The proxy normalizes `/api/../api` to `/api` and forwards
/// the normalized request line, so the upstream sees the canonical path.
#[test]
fn dot_segment_path_should_be_handled_safely() {
    // Arrange
    let mut cfg = super::minimal_config();
    let srv = TestServer::start_http_upstream_that_echoes_request_line_with_config(&mut cfg);

    // Act
    let exchange = super::replay_normalized_on("uri/dot_segment_path.http", srv.port());

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "a dot-segment path is normalized and proxied; got: {:?}",
        exchange.outcome
    );
    let body = String::from_utf8_lossy(&exchange.raw);
    assert!(
        body.contains("GET /api HTTP/1.1"),
        "the upstream must receive the normalized request line; upstream saw: {body}"
    );
}

/// Percent-encoded Unicode characters in query strings must be forwarded
/// verbatim.  APIs that accept internationalised inputs rely on the
/// proxy preserving UTF-8 encoded sequences such as CJK characters
/// (%E4%B8%AD), emoji (%F0%9F%91%8D), and Latin accented chars (%C3%A9).
#[test]
fn unicode_encoded_query_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let resp = replay_fixture_with_request_line_echo("uri/unicode_encoded_query.http");

    // Assert
    assert!(
        resp.contains(HTTP_REPLAY_OK_RESPONSE),
        "Request with Unicode percent-encoded query parameters should be proxied; got: {resp}"
    );
    assert!(
        resp.contains(
            "GET /api?name=%E4%B8%AD%E6%96%87&emoji=%F0%9F%91%8D&latin=%C3%A9t%C3%A9 HTTP/1.1"
        ),
        "Upstream must receive percent-encoded Unicode query parameters unchanged; upstream saw: {resp}"
    );
}

/// A null byte encoded as `%00` in the path is a classic injection
/// technique exploited against C-string-based path handling and some
/// filesystem access routines.
///
/// Raw NUL bytes in a path are rejected during normalization. The
/// percent-encoded form is the same byte after decoding, so the proxy must
/// reject it too. Forwarding an encoded NUL hands a truncated path to any
/// backend that treats the decoded byte as a terminator.
#[test]
fn null_byte_encoded_in_path_should_be_rejected() {
    // Arrange
    // The fixture carries `/api/%00secret`.

    // Act
    let exchange = replay_fixture_exchange("uri/null_byte_in_path.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "a path containing %00 must be rejected with 400; got: {:?} {:?}",
        exchange.outcome,
        String::from_utf8_lossy(&exchange.raw)
    );
}

/// A null byte encoded as `%00` in the query reaches any upstream that
/// percent-decodes its query parameters, where the decoded byte can
/// truncate a value at a C-string boundary.
///
/// The query normalizer rejects a raw NUL byte, so the proxy must reject the
/// percent-encoded form too.
#[test]
fn null_byte_encoded_in_query_should_be_rejected() {
    // Arrange
    // The fixture carries `/api?name=%00secret`.

    // Act
    let exchange = replay_fixture_exchange("uri/null_byte_in_query.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "a query containing %00 must be rejected with 400; got: {:?} {:?}",
        exchange.outcome,
        String::from_utf8_lossy(&exchange.raw)
    );
}

/// Double-encoded path traversal (`%2e%2e` for `..`) is a well-known
/// bypass for path-traversal filters that only check for literal `../`.
///
/// The proxy forwards the double-encoded path without decoding it, so no
/// filter re-evaluation happens after a decode. The exact request line the
/// upstream receives is pinned.
#[test]
fn double_encoded_path_traversal_should_be_handled_safely() {
    // Arrange
    let mut cfg = super::minimal_config();
    let srv = TestServer::start_http_upstream_that_echoes_request_line_with_config(&mut cfg);

    // Act
    let exchange = super::replay_normalized_on("uri/path_traversal_encoded.http", srv.port());

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "a double-encoded traversal is forwarded, not decoded; got: {:?}",
        exchange.outcome
    );
    let body = String::from_utf8_lossy(&exchange.raw);
    assert!(
        body.contains("GET /api/%2e%2e/%2e%2e/etc/passwd HTTP/1.1"),
        "the upstream must receive the double-encoded path undecoded; upstream saw: {body}"
    );
}
