use super::{echoed_header_values, echoed_request, with_single_upstream};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::replay::{Exchange, ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::upstream::start_http_upstream_that_echoes;

/// A helper for the forwarding tests: a fixed exchange built from raw
/// request bytes with an explicit timeout.
fn send(bytes: &[u8], port: u16, timeout: std::time::Duration) -> Exchange {
    let plan = WritePlan::single(bytes.to_vec());
    replay(TEST_HOST, port, &plan, ReadPolicy::OneResponse, timeout)
}

/// A Content-Length framed POST body reaches the echo upstream with exact
/// body bytes.
#[test]
fn content_length_body_reaches_the_upstream_byte_exact() {
    // Arrange
    let request = b"POST /api HTTP/1.1\r\nHost: snakeway.test:8080\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";

    // Act
    let exchange = with_single_upstream(start_http_upstream_that_echoes(), |proxy_port| {
        send(request, proxy_port, super::EXCHANGE_TIMEOUT)
    });

    // Assert
    assert_eq!(exchange.status(), Some(200));
    let echoed = echoed_request(&exchange);
    assert_eq!(
        echoed["body"], "{\"ok\":true}",
        "the upstream must receive the exact body bytes"
    );
    assert_eq!(
        echoed["body_bytes"], 11,
        "the upstream must count 11 body bytes"
    );
}

/// A chunked POST body is re-framed, and the payload arrives with the exact
/// bytes.
///
/// The client's `Transfer-Encoding` value is stripped as a hop-by-hop
/// header, but the proxy re-chunks the body upstream, so the upstream
/// receives `Transfer-Encoding: chunked` with the proxy's own framing. This
/// pins Pingora behavior through Snakeway config.
#[test]
fn chunked_body_reaches_the_upstream_byte_exact() {
    // Arrange
    let request = b"POST /api HTTP/1.1\r\nHost: snakeway.test:8080\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n";

    // Act
    let exchange = with_single_upstream(start_http_upstream_that_echoes(), |proxy_port| {
        send(request, proxy_port, super::EXCHANGE_TIMEOUT)
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "a chunked POST must be proxied; got: {:?}",
        exchange.outcome
    );
    let echoed = echoed_request(&exchange);
    assert_eq!(
        echoed["body"], "{\"ok\":true}",
        "the chunked payload must arrive byte exact"
    );
    assert_eq!(
        echoed["body_bytes"], 11,
        "the upstream must receive the 11 payload bytes"
    );
    assert_eq!(
        echoed_header_values(&echoed, "transfer-encoding"),
        vec!["chunked".to_string()],
        "the proxy's own re-chunked framing carries one transfer-encoding upstream"
    );
}

/// A GET with a body forwards the body: RFC 9110 does not prohibit it and
/// the proxy must not discard it.
#[test]
fn get_with_body_forwards_the_body() {
    // Arrange
    let request =
        b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\nContent-Length: 12\r\n\r\nrequest-body";

    // Act
    let exchange = with_single_upstream(start_http_upstream_that_echoes(), |proxy_port| {
        send(request, proxy_port, super::EXCHANGE_TIMEOUT)
    });

    // Assert
    assert_eq!(exchange.status(), Some(200));
    let echoed = echoed_request(&exchange);
    assert_eq!(
        echoed["body"], "request-body",
        "a GET body must be forwarded"
    );
    assert_eq!(echoed["body_bytes"], 12);
}

/// Cookie values arrive intact: the special-character cookie header the
/// fixture carries is forwarded without re-parsing or re-encoding.
#[test]
fn cookie_values_arrive_intact() {
    // Arrange
    let fixture = std::fs::read_to_string(super::fixture_path("cookies/cookie_special_chars.http"))
        .expect("fixture readable");
    let cookie = fixture
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("cookie:"))
        .expect("the fixture must carry a Cookie header")
        .split_once(':')
        .expect("header form")
        .1
        .trim()
        .to_string();

    // Act
    let exchange = with_single_upstream(start_http_upstream_that_echoes(), |proxy_port| {
        super::replay_normalized_on("cookies/cookie_special_chars.http", proxy_port)
    });

    // Assert
    assert_eq!(exchange.status(), Some(200));
    let echoed = echoed_request(&exchange);
    assert_eq!(
        echoed_header_values(&echoed, "cookie"),
        vec![cookie],
        "the cookie must arrive intact"
    );
}
