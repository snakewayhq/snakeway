mod browsers;
mod connection;
mod cookies;
mod encoding;
mod forwarding;
mod headers;
mod lifecycle;
mod malformed;
mod raw_bytes;
mod raw_smuggling;
mod security;
mod smuggling;
mod uri;

use snakeway_tests::conf::{ConfigBuilder, minimal_http_runtime_config};
use snakeway_tests::constants::{FIXTURES_HTTP_DIR, TEST_HOST};
use snakeway_tests::harness::replay::{Exchange, ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::{TestServer, normalize_http_newlines};
use std::time::Duration;

/// The exchange budget for engine driven replay tests. Rejections answer in
/// milliseconds, so a hung proxy burns the budget and fails the test through
/// the outcome.
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(3);

/// The exchange budget for tests that wait on a configured proxy timeout,
/// with a 2x margin over the 2 second body timeout.
pub const EXCHANGE_TIMEOUT_MAX: Duration = Duration::from_secs(15);

/// The body bytes the proxy forwards upstream for the 100-continue fixture:
/// the 11 byte payload re-chunked with framing overhead. This pins Pingora
/// behavior through Snakeway config.
pub const EXPECTED_FORWARDED_BODY_BYTES: u64 = 21;

/// The quiet period the counting upstream waits for further requests before
/// it stops parsing a connection. Derived from the exchange budget: a
/// keep-alive gap shorter than this reads as idle, not abandoned.
pub const QUIET_PERIOD: Duration = Duration::from_millis(500);

pub fn replay_fixture(path: &str) -> String {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);

    srv.replay_http_fixture(path)
}

/// Replay a fixture against an upstream that echoes the request line it
/// received, so tests can assert on what the proxy forwarded.
pub fn replay_fixture_with_request_line_echo(path: &str) -> String {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_that_echoes_request_line_with_config(&mut cfg);

    srv.replay_http_fixture(path)
}

/// The absolute path of an HTTP fixture.
pub fn fixture_path(path: &str) -> String {
    format!("{FIXTURES_HTTP_DIR}/{path}")
}

/// The raw bytes of a raw mode fixture.
pub fn raw_fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES_HTTP_DIR}/{name}")).expect("raw fixture readable")
}

/// Starts the default config server against an upstream the test already
/// bound, and returns only the proxy port. For tests that need the port
/// before the exchange starts.
pub fn proxy_port_for_single_upstream(upstream_port: u16) -> u16 {
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(upstream_port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    srv.port()
}

/// Runs `serve` against the default HTTP config with the instant response
/// upstream, handing the test the proxy's listener port.
pub fn with_instant_upstream(serve: impl FnOnce(u16) -> Exchange) -> Exchange {
    let mut cfg = minimal_http_runtime_config();
    let srv = TestServer::start_http_upstream_with_config(&mut cfg);
    serve(srv.port())
}

/// Replays a fixture with the engine against the default HTTP config and the
/// instant response upstream: normalized bytes, one write, exactly one
/// response read. A timeout fails the test through the outcome, so a hung
/// proxy can never satisfy a rejection assertion.
pub fn replay_fixture_exchange(path: &str) -> Exchange {
    with_instant_upstream(|port| replay_normalized_on(path, port))
}

/// Parses the JSON body the echo upstream returns, so a test can assert on
/// the request the upstream received. Panics with the raw stream when the
/// exchange carries no JSON body.
pub fn echoed_request(exchange: &Exchange) -> serde_json::Value {
    let raw = String::from_utf8_lossy(&exchange.raw);
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or_else(|| panic!("the exchange must carry a response body; stream: {raw}"));
    serde_json::from_str(body)
        .unwrap_or_else(|err| panic!("the echo body must be JSON ({err}); stream: {raw}"))
}

/// Returns the values of every header named `name` that the echo upstream
/// received, in wire order.
pub fn echoed_header_values(echoed: &serde_json::Value, name: &str) -> Vec<String> {
    echoed["headers"]
        .as_array()
        .expect("the echo body must list headers")
        .iter()
        .filter(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str().expect("header value").to_string())
        .collect()
}

/// Replays a fixture against a server whose single upstream is the caller's
/// already bound `upstream_port`, so count and echo assertions land on the
/// exact upstream the test owns.
pub fn with_single_upstream(upstream_port: u16, serve: impl FnOnce(u16) -> Exchange) -> Exchange {
    let mut cfg = ConfigBuilder::default()
        .with_single_upstream_ingress(upstream_port as i64)
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    serve(srv.port())
}

/// Replays a fixture's bytes normalized, with one response read, against the
/// proxy listening on `port`.
pub fn replay_normalized_on(path: &str, port: u16) -> Exchange {
    let bytes = std::fs::read(fixture_path(path)).expect("fixture readable");
    replay_bytes_on(normalize_http_newlines(bytes), port)
}

/// Replays a fixture's bytes normalized, with one response read, against the
/// proxy listening on `port`, with the exchange budget the caller picks.
/// The extra round trip of a multi response exchange earns a wider budget.
pub fn replay_normalized_on_with_budget(path: &str, port: u16, timeout: Duration) -> Exchange {
    let bytes = std::fs::read(fixture_path(path)).expect("fixture readable");
    let plan = WritePlan::single(normalize_http_newlines(bytes));
    replay(TEST_HOST, port, &plan, ReadPolicy::OneResponse, timeout)
}

/// Replays raw bytes unmodified against the proxy listening on `port`.
pub fn replay_bytes_on(bytes: Vec<u8>, port: u16) -> Exchange {
    let plan = WritePlan::single(bytes);
    replay(
        TEST_HOST,
        port,
        &plan,
        ReadPolicy::OneResponse,
        EXCHANGE_TIMEOUT,
    )
}

/// The minimal HTTP config the replay tests build on.
pub fn minimal_config() -> snakeway::testing_api::conf::types::RuntimeConfig {
    minimal_http_runtime_config()
}
