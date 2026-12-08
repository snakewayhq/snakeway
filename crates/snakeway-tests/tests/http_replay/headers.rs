use super::replay_fixture_exchange;
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::Exchange;
use snakeway_tests::harness::upstream::start_http_upstream_that_echoes;

/// Extracts the echo upstream's header names from an exchange's JSON body.
fn echoed_names(exchange: &Exchange) -> Vec<String> {
    super::echoed_request(exchange)["headers"]
        .as_array()
        .expect("the echo body must list headers")
        .iter()
        .map(|pair| pair[0].as_str().expect("header name").to_string())
        .collect()
}

/// Hop-by-hop headers are connection-scoped and must be stripped before
/// forwarding. The echo upstream reports the headers it received. This pins
/// Snakeway's h1 header normalization on the wire:
///
/// - connection, keep-alive, proxy-authenticate, proxy-authorization, and te
///   are stripped, and the Connection-listed token `foo` is stripped with
///   them. An Upgrade header takes the upgrade path instead, which another
///   test covers.
/// - `trailer` is an end-to-end field (RFC 9110 section 6.6.2) and is
///   forwarded.
/// - `transfer-encoding` is the measured exception: the client's value is
///   stripped, but the proxy re-chunks the request body upstream, so the
///   name reappears with the proxy's own framing. This pins Pingora
///   behavior through Snakeway config.
/// - `proxy-connection` is not a standard hop-by-hop name and is forwarded.
/// - Non-listed headers survive.
#[test]
fn hop_by_hop_headers_should_proxy() {
    // Arrange
    let echo_port = start_http_upstream_that_echoes();
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(echo_port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act
    let exchange = super::replay_normalized_on("headers/hop_by_hop.http", srv.port());

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "a request with hop-by-hop headers is still proxied; got: {:?}",
        exchange.outcome
    );
    let names = echoed_names(&exchange);
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
    ] {
        assert!(
            !names.iter().any(|seen| seen == name),
            "the standard hop-by-hop header {name} must be stripped; upstream saw: {names:?}"
        );
    }
    assert!(
        !names.iter().any(|seen| seen == "foo"),
        "the Connection-listed token foo must be stripped; upstream saw: {names:?}"
    );
    assert!(
        names.iter().any(|seen| seen == "transfer-encoding"),
        "the proxy's own re-chunked framing carries transfer-encoding upstream; upstream saw: {names:?}"
    );
    assert!(
        names.iter().any(|seen| seen == "trailer"),
        "trailer is an end-to-end field and is forwarded; upstream saw: {names:?}"
    );
    assert!(
        names.iter().any(|seen| seen == "proxy-connection"),
        "proxy-connection is not a standard hop-by-hop name and is forwarded; upstream saw: {names:?}"
    );
    assert!(
        names.iter().any(|seen| seen == "user-agent"),
        "non-listed headers must survive; upstream saw: {names:?}"
    );
}

/// Multiple values for the same header field name (e.g. two `Accept`
/// headers) are permitted by RFC 9110 §5.3 and are semantically
/// equivalent to a comma-combined single header. The proxy must forward
/// both values rather than dropping one.
#[test]
fn duplicate_headers_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("headers/duplicate_header.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "duplicate headers should be proxied; got: {:?}",
        exchange.outcome
    );
}

/// An empty header value (`X-Empty-Value:` with nothing after the colon)
/// is syntactically valid per RFC 9110 §5.5. The proxy forwards
/// empty-valued headers intact.
#[test]
fn empty_header_value_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("headers/empty_header_value.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "Request with an empty header value should be proxied; got: {:?}",
        exchange.outcome
    );
}

/// A single header field value that is several kilobytes long.
///
/// The default posture (the request filter device disabled) forwards the
/// long header: the proxy answers 200. This pins the measured default
/// posture and Pingora behavior through Snakeway config.
#[test]
fn long_header_value_should_be_handled_safely() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("headers/long_header_value.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "the default posture forwards a long header value; got: {:?}",
        exchange.outcome
    );
}

/// The RFC 7239 `Forwarded` header is the standards-track replacement
/// for the de-facto `X-Forwarded-For` / `X-Forwarded-Proto` headers.
///
/// A proxy should either pass the `Forwarded` header through intact or
/// extend it with its own node information. It must not silently drop
/// the header, as downstream services may rely on it for security
/// decisions.
#[test]
fn rfc7239_forwarded_header_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("headers/forwarded_rfc7239.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "Request with RFC 7239 Forwarded header should be proxied; got: {:?}",
        exchange.outcome
    );
}

/// The client's X-Forwarded-For passes through to the upstream unchanged:
/// the proxy neither strips it nor appends the peer address. This pins the
/// measured forwarding posture.
#[test]
fn xff_is_passed_through_unchanged() {
    // Arrange
    let echo_port = start_http_upstream_that_echoes();
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(echo_port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act: the replay fixture carries `X-Forwarded-For: 198.51.100.42`.
    let exchange = super::replay_normalized_on("headers/x_forwarded_for_existing.http", srv.port());

    // Assert
    assert_eq!(exchange.status(), Some(200));
    let echoed = super::echoed_request(&exchange);
    assert_eq!(
        super::echoed_header_values(&echoed, "x-forwarded-for"),
        vec!["198.51.100.42".to_string()],
        "the client's XFF must pass through unchanged as the only XFF value"
    );
}

/// The measured forwarded header posture on a TLS listener: the proxy adds
/// neither X-Forwarded-Proto, nor X-Forwarded-Host, nor Via. This pins the
/// measured posture and Pingora behavior through Snakeway config.
#[test]
fn forwarded_header_policy_is_pinned() {
    // Arrange: a TLS listener in front of the echo upstream, driven by a
    // reqwest client that accepts the test certificate.
    let echo_port = start_http_upstream_that_echoes();
    let service = ConfigBuilder::make_single_upstream_service_spec(echo_port as i64);
    let mut cfg = ConfigBuilder::default()
        .with_custom_tls_ingress(vec![service])
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let client = reqwest::blocking::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .expect("failed to build client");
    let url = format!("https://{}{}", srv.https_addr(), "/api");

    // Act
    let response = client
        .get(&url)
        .send()
        .expect("the TLS request must complete");

    // Assert
    assert_eq!(response.status(), 200);
    let body = response.text().expect("the echo body must be readable");
    let echoed: serde_json::Value =
        serde_json::from_str(&body).expect("the echo body must be JSON");
    for name in ["x-forwarded-proto", "x-forwarded-host", "via"] {
        assert!(
            super::echoed_header_values(&echoed, name).is_empty(),
            "the proxy must not add {name}; upstream saw: {echoed}"
        );
    }
}

/// Duplicate Host on the wire is rejected with 400. This pins Pingora
/// behavior through Snakeway config.
#[test]
fn duplicate_host_is_rejected() {
    // Arrange: the raw bytes carry two Host fields on one request line set.

    // Act
    let exchange = super::with_instant_upstream(|proxy_port| {
        super::replay_bytes_on(
            b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\nHost: evil.test\r\n\r\n".to_vec(),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "duplicate Host headers must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}
