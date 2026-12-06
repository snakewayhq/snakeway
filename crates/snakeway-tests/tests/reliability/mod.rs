mod chunked;
mod client_abort;
mod pool;
mod redirect;
mod retries;
mod timeouts;
mod upstream_faults;

use confval::source::Located;
use snakeway::testing_api::conf::types::{HealthCheckSpec, ServiceRouteSpec, ServiceSpec};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::replay::{Exchange, ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::server::admin_client;
use snakeway_tests::harness::upstream::start_http_upstream;
use std::time::{Duration, Instant};

/// The exchange budget for tests that do not wait on a configured timeout.
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(3);

/// The path the fault service routes.
pub const FAULT_PATH: &str = "/api";

/// The path the healthy service routes.
pub const HEALTHY_PATH: &str = "/healthy";

/// A GET request for `path` on the test host.
pub fn get_request(path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: {TEST_HOST}:8080\r\n\r\n").into_bytes()
}

/// Sends `request` in one write to the proxy listening on `port` and reads
/// one response.
pub fn exchange(port: u16, request: Vec<u8>, timeout: Duration) -> Exchange {
    replay(
        TEST_HOST,
        port,
        &WritePlan::single(request),
        ReadPolicy::OneResponse,
        timeout,
    )
}

/// The bytes of an exchange after the response head.
pub fn body_after_head(exchange: &Exchange) -> &[u8] {
    let end = exchange
        .raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("the exchange must carry a response head");
    &exchange.raw[end + 4..]
}

/// A service named `name` that routes `path` to one upstream on `port`.
pub fn service(name: &str, path: &str, port: u16) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached(name.to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached(path.to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(ConfigBuilder::make_tcp_upstream(
            port as i64,
            false,
        ))],
        ..Default::default()
    }
}

/// Starts a proxy from [`fault_and_healthy_config`].
pub fn start_fault_and_healthy_proxy(fault_port: u16) -> TestServer {
    let mut cfg = fault_and_healthy_config(fault_port).build();
    TestServer::start_with_bound_upstreams(&mut cfg)
}

/// A config that routes [`FAULT_PATH`] to `fault_port` and [`HEALTHY_PATH`]
/// to a healthy upstream, so a test can prove the proxy still serves after
/// the fault. The fault service has health checks on with a threshold of
/// one, and the admin listener is on.
pub fn fault_and_healthy_config(fault_port: u16) -> ConfigBuilder {
    let mut fault = service("fault", FAULT_PATH, fault_port);
    fault.health_check = Some(Located::detached(HealthCheckSpec {
        enable: Located::detached(true),
        failure_threshold: Located::detached(1),
        unhealthy_cooldown_seconds: Located::detached(60),
    }));
    let healthy = service("healthy", HEALTHY_PATH, start_http_upstream());
    ConfigBuilder::default()
        .with_custom_ingress(vec![fault, healthy])
        .with_admin_ingress()
}

/// The admin upstreams view counters and health for the upstream on `port`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamStatus {
    pub active: u64,
    pub total: u64,
    pub successes: u64,
    pub failures: u64,
    pub healthy: bool,
}

/// One request that failed on an upstream whose health check threshold is
/// one, so the failure also marks the upstream unhealthy.
pub const ONE_FAILURE_UNHEALTHY: UpstreamStatus = UpstreamStatus {
    active: 0,
    total: 1,
    successes: 0,
    failures: 1,
    healthy: false,
};

/// One request that succeeded on a healthy upstream.
pub const ONE_SUCCESS: UpstreamStatus = UpstreamStatus {
    active: 0,
    total: 1,
    successes: 1,
    failures: 0,
    healthy: true,
};

/// One request that ended because of the client, with no outcome recorded
/// against the upstream, which stays healthy.
pub const NO_OUTCOME: UpstreamStatus = UpstreamStatus {
    active: 0,
    total: 1,
    successes: 0,
    failures: 0,
    healthy: true,
};

/// Reads the admin upstreams view counters for the upstream on `port`.
pub fn upstream_counters(srv: &TestServer, port: u16) -> UpstreamStatus {
    let body = admin_client()
        .get(format!("{}/admin/upstreams", srv.admin_url()))
        .send()
        .expect("the admin upstreams request must complete")
        .text()
        .expect("the admin upstreams body must be readable");
    let json: serde_json::Value =
        serde_json::from_str(&body).expect("the admin upstreams body must be JSON");
    let suffix = format!(":{port}");
    let view = json["services"]
        .as_object()
        .expect("the view must list services")
        .values()
        .filter_map(|upstreams| upstreams.as_object())
        .flat_map(|upstreams| upstreams.iter())
        .find(|(endpoint, _)| endpoint.ends_with(&suffix))
        .map(|(_, view)| view.clone())
        .unwrap_or_else(|| panic!("no upstream on port {port} in the view: {json}"));
    let count = |field: &str| view[field].as_u64().unwrap_or(0);
    UpstreamStatus {
        active: count("active_requests"),
        total: count("total_requests"),
        successes: count("total_successes"),
        failures: count("total_failures"),
        healthy: view["health"]["healthy"].as_bool().unwrap_or(false),
    }
}

/// How long [`settled_counters`] waits between two reads of the view.
const SETTLE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Reads the counters for the upstream on `port` until `total` requests
/// started, none is still in flight, and two reads in a row agree, so a test
/// reads the outcome only after the proxy finished the request. Panics when
/// `timeout` passes first.
pub fn settled_counters(
    srv: &TestServer,
    port: u16,
    total: u64,
    timeout: Duration,
) -> UpstreamStatus {
    let deadline = Instant::now() + timeout;
    let mut previous = None;
    loop {
        let counters = upstream_counters(srv, port);
        let finished = counters.active == 0 && counters.total >= total;
        if finished && previous == Some(counters) {
            return counters;
        }
        assert!(
            Instant::now() < deadline,
            "the upstream on port {port} did not settle at {total} requests: {counters:?}"
        );
        previous = Some(counters);
        std::thread::sleep(SETTLE_POLL_INTERVAL);
    }
}

/// The values of every field named `name` in the response head of an
/// exchange, in wire order. Names compare without case.
pub fn response_header_values(exchange: &Exchange, name: &str) -> Vec<String> {
    let raw = String::from_utf8_lossy(&exchange.raw);
    let head = raw.split("\r\n\r\n").next().unwrap_or_default();
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(field, _)| field.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
        .collect()
}
