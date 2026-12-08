use super::{start_tls_proxy, tls_port};
use snakeway_tests::constants::{HTTP_RESPONSE_BODY, ROUTE_PATH_API};
use snakeway_tests::harness::tls_probe::handshake;

const H2: &[u8] = b"h2";
const HTTP_1_1: &[u8] = b"http/1.1";

/// The ALPN protocol an HTTP/2 enabled listener selects for `offered`.
fn selected_by_h2_listener(offered: &[&[u8]]) -> Option<Vec<u8>> {
    let srv = start_tls_proxy(true);
    handshake(tls_port(&srv), &rustls::version::TLS13, offered)
        .expect("the handshake must complete")
        .alpn
}

/// An HTTP/2 enabled listener selects http/1.1 for a client that offers
/// only http/1.1. This pins Pingora behavior through Snakeway config.
#[test]
fn h2_listener_selects_http_1_1_when_only_http_1_1_is_offered() {
    // Arrange
    let offered = [HTTP_1_1];

    // Act
    let selected = selected_by_h2_listener(&offered);

    // Assert
    assert_eq!(selected.as_deref(), Some(HTTP_1_1));
}

/// An HTTP/2 enabled listener selects h2 for a client that offers h2 first.
/// This pins Pingora behavior through Snakeway config.
#[test]
fn h2_listener_selects_h2_when_h2_is_offered() {
    // Arrange
    let offered = [H2, HTTP_1_1];

    // Act
    let selected = selected_by_h2_listener(&offered);

    // Assert
    assert_eq!(selected.as_deref(), Some(H2));
}

/// A listener with HTTP/2 off offers no ALPN protocol, so even a client that
/// offers h2 completes the handshake with none selected and must speak
/// HTTP/1.1. This pins Pingora behavior through Snakeway config.
#[test]
fn h1_listener_selects_no_alpn_protocol() {
    // Arrange
    let srv = start_tls_proxy(false);

    // Act
    let negotiated = handshake(tls_port(&srv), &rustls::version::TLS13, &[H2, HTTP_1_1]);

    // Assert
    assert_eq!(negotiated.map(|n| n.alpn), Ok(None));
}

/// An HTTP/1.1 only client is served over HTTP/1.1 by an HTTP/2 enabled
/// listener.
#[test]
fn http_1_1_client_is_served_by_an_h2_listener() {
    // Arrange
    let srv = start_tls_proxy(true);
    let client = reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true)
        .http1_only()
        .build()
        .expect("the client must build");
    let url = format!("{}{ROUTE_PATH_API}", srv.https_url());

    // Act
    let response = client.get(url).send().expect("the request must complete");

    // Assert
    assert_eq!(response.version(), reqwest::Version::HTTP_11);
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        response.text().expect("the body must read"),
        HTTP_RESPONSE_BODY
    );
}
