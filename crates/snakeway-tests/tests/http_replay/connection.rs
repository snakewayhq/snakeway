use super::{EXPECTED_FORWARDED_BODY_BYTES, replay_fixture_exchange};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::upstream::start_hundred_then_final_upstream;

/// HTTP/1.0 remains in use by legacy clients, health-check tools, and
/// some load balancers.  An HTTP/1.1 reverse proxy should accept HTTP/1.0
/// requests and proxy them upstream, upgrading the outgoing connection
/// to HTTP/1.1 as needed.
#[test]
fn http10_get_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("connection/http10_get.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "HTTP/1.0 GET should be proxied; got: {:?}",
        exchange.outcome
    );
}

/// HTTP/1.0 did not require a `Host` header (it became mandatory in 1.1), so
/// a Host-less HTTP/1.0 request is legal on the wire. The proxy cannot route
/// it without an authority, so the failure is the client's: the proxy
/// rejects it with 400. This pins Pingora behavior through Snakeway config.
#[test]
fn http10_without_host_should_be_a_client_error() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("connection/http10_no_host.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "a Host-less HTTP/1.0 request must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// HTTP/1.0 clients that want persistent connections include a
/// `Connection: Keep-Alive` header (a pre-standard negotiation that
/// predates HTTP/1.1 persistent connections).
///
/// The proxy forwards the request and returns a successful response.
#[test]
fn http10_keep_alive_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("connection/http10_keep_alive.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "HTTP/1.0 with Connection: Keep-Alive should be proxied; got: {:?}",
        exchange.outcome
    );
}

/// `Connection: close` instructs the proxy to close the connection
/// after the response is sent. The proxy proxies the request and then
/// closes: the exchange observes the close after the response boundary.
#[test]
fn connection_close_header_should_proxy() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("connection/connection_close.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "Request with Connection: close should still be proxied; got: {:?}",
        exchange.outcome
    );
    assert!(
        exchange.closed_after_response,
        "the proxy must close the connection after the response; trailing: {:?}",
        String::from_utf8_lossy(&exchange.trailing)
    );
}

/// `Expect: 100-continue` with an upstream that sends the interim response.
///
/// The proxy does not auto-generate 100 Continue. Only an upstream that
/// sends one can produce it: the upstream sends 100 then 200, and the
/// client sees both in order, with the interim first. The request body
/// reaches the upstream before the upstream answers. This pins Pingora
/// behavior through Snakeway config.
#[test]
fn expect_100_continue_should_eventually_proxy() {
    // Arrange: one upstream, so the forwarded request cannot land anywhere
    // else.
    let upstream = start_hundred_then_final_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(upstream.port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act: the interim 100 adds a round trip, so the budget widens to the
    // batch's five second target.
    let exchange = super::replay_normalized_on_with_budget(
        "connection/expect_100_continue.http",
        srv.port(),
        std::time::Duration::from_secs(5),
    );

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "the final status after the interim 100 must be the upstream's 200; got: {:?}",
        exchange.outcome
    );
    let body = String::from_utf8_lossy(&exchange.raw);
    let hundred = body.find("100 Continue");
    let two_hundred = body.find("200 OK");
    assert!(
        hundred.is_some() && two_hundred.is_some() && hundred < two_hundred,
        "the interim 100 must arrive before the final 200; stream: {body}"
    );
    assert_eq!(
        upstream.body_bytes_received(),
        EXPECTED_FORWARDED_BODY_BYTES,
        "the request body must reach the upstream before the upstream answers"
    );
}

/// A request with 50 custom extension headers.
///
/// HTTP/1.1 does not impose a limit on the number of header fields. The
/// default posture (the request filter device disabled) forwards all 50
/// fields: the proxy answers 200. This pins the measured default posture
/// and Pingora behavior through Snakeway config.
#[test]
fn many_header_fields_should_be_handled_safely() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("connection/many_header_fields.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "the default posture forwards a request with 50 header fields; got: {:?}",
        exchange.outcome
    );
}
