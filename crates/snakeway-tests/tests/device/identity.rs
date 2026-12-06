use confval::source::Located;
use pretty_assertions::assert_eq;
use reqwest::StatusCode;
use snakeway_tests::conf::{ConfigBuilder, minimal_http_runtime_config};
use snakeway_tests::harness::TestServer;
use std::time::Duration;

/// Identity device is optional. If not configured, the proxy should still work.
#[test]
fn identity_without_user_agent() {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let res = srv.get("/api").send().unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

/// Identity device with a recognized user-agent string should enrich the request
/// and still proxy successfully.
#[test]
fn identity_with_user_agent() {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let res = srv
        .get("/api")
        .header(
            "user-agent",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        )
        .send()
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

/// A mobile user-agent header should be handled without error.
#[test]
fn mobile_user_agent_is_handled() {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let res = srv
        .get("/api")
        .header(
            "user-agent",
            "Mozilla/5.0 (Linux; Android 10; SM-G973F) AppleWebKit/537.36",
        )
        .send()
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

/// An oversized user-agent header should be accepted but potentially truncated.
/// It must not crash or reject.
#[test]
fn oversized_user_agent_is_ignored() {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let big_ua = "a".repeat(4096);
    let res = srv.get("/api").header("user-agent", big_ua).send().unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

/// Sends one request with a spoofed X-Forwarded-For value that is unique to
/// `index`, and returns the response status.
fn send_with_spoofed_xff(srv: &TestServer, index: u32) -> StatusCode {
    srv.get("/api")
        .header(
            "x-forwarded-for",
            format!("10.9.{}.{}", index / 250, index % 250),
        )
        .send()
        .unwrap()
        .status()
}

/// The most probes [`burst_then_probe_until_limited`] sends after the burst.
const MAX_PROBES: u32 = 6;

/// Sends a burst of requests, then sends probes half an interval apart until
/// one is rejected or [`MAX_PROBES`] have gone out. Returns every response
/// status in order.
///
/// The limiter compares the count of the last completed interval, and it
/// reports no count once two intervals pass without a request. The first
/// interval starts when the limiter is created, not at the first request, so
/// no fixed wait finds the window. A probe that arrives after an interval
/// ends starts the next one and reads the count of the interval that ended.
/// With probes half an interval apart, the first such probe arrives before
/// two intervals pass. Twice the budget plus two requests puts more than the
/// budget in one interval, even when the burst spans a rollover.
fn burst_then_probe_until_limited(
    srv: &TestServer,
    budget: u32,
    interval: Duration,
) -> Vec<StatusCode> {
    let burst = 2 * budget + 2;
    let mut statuses: Vec<StatusCode> = (0..burst)
        .map(|index| send_with_spoofed_xff(srv, index))
        .collect();
    for probe in 0..MAX_PROBES {
        if statuses.contains(&StatusCode::TOO_MANY_REQUESTS) {
            break;
        }
        std::thread::sleep(interval / 2);
        statuses.push(send_with_spoofed_xff(srv, burst + probe));
    }
    statuses
}

/// With no trusted proxies configured, the identity device ignores a
/// client's X-Forwarded-For and resolves the peer address.
///
/// The L7 rate limiter keys on the resolved identity IP. Each request carries
/// a different spoofed X-Forwarded-For value, so the requests share one
/// budget only when the identity resolves the peer. If the identity trusted
/// the spoofed values, every request would draw a fresh budget and no
/// request would be rejected.
#[test]
fn untrusted_xff_is_ignored() {
    // Arrange
    let mut cfg = ConfigBuilder::default()
        .with_http_ingress()
        .with_identity_device(ConfigBuilder::make_identity_device())
        .with_request_rate_limiting(3, 1)
        .build();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    // Act
    let statuses = burst_then_probe_until_limited(&srv, 3, Duration::from_secs(1));

    // Assert
    assert!(
        statuses.contains(&StatusCode::TOO_MANY_REQUESTS),
        "a spoofed XFF must not give each request a fresh budget; statuses: {statuses:?}"
    );
    assert!(
        statuses
            .iter()
            .all(|status| *status == StatusCode::OK || *status == StatusCode::TOO_MANY_REQUESTS),
        "every request must be proxied or rate limited; statuses: {statuses:?}"
    );
}

/// Trusted proxy config should accept XFF without error
#[test]
fn trusted_proxy_allows_xff() {
    let mut cfg = ConfigBuilder::default()
        .with_http_ingress()
        .with_identity_device(ConfigBuilder::make_identity_device_with_trusted_proxy())
        .build();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let res = srv
        .get("/api")
        .header("x-forwarded-for", "1.1.1.1, 127.0.0.1")
        .header(
            "user-agent",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        )
        .send()
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}

/// GeoIP-disabled config must not fail identity processing
#[test]
fn geoip_disabled_does_not_break_identity() {
    let mut id = ConfigBuilder::make_identity_device();
    id.enable_geoip = Located::detached(false);
    let mut cfg = ConfigBuilder::default()
        .with_http_ingress()
        .with_identity_device(id)
        .build();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    let res = srv
        .get("/api")
        .header(
            "user-agent",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        )
        .send()
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
}
