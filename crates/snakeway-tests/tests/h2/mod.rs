mod abuse;
mod end_to_end;
mod framing;
mod goaway;
mod grpc;
mod normalization;
mod reset;
mod slow_reader;
mod streams;
mod windows;

use confval::source::Located;
use snakeway::testing_api::conf::types::{Http2Spec, ServiceRouteSpec, ServiceSpec};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};
use std::time::Duration;

/// The exchange budget for tests that do not wait on a configured value.
pub const H2_TIMEOUT: Duration = Duration::from_secs(3);

/// A service that routes every path on the test host to one upstream on
/// `port`.
pub fn upstream_service(port: u16, use_tls: bool) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached("h2".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached("/".to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(ConfigBuilder::make_tcp_upstream(
            port as i64,
            use_tls,
        ))],
        ..Default::default()
    }
}

/// Starts a proxy with an HTTP/2 TLS listener in front of `service`.
pub fn start_h2_proxy(service: ServiceSpec) -> TestServer {
    let mut cfg = ConfigBuilder::default()
        .with_custom_h2_tls_ingress(vec![service])
        .build();
    TestServer::start_with_bound_upstreams(&mut cfg)
}

/// Starts a proxy with an HTTP/2 TLS listener in front of `service`, with the
/// given HTTP/2 options.
pub fn start_h2_proxy_with_http2_options(service: ServiceSpec, http2: Http2Spec) -> TestServer {
    let mut cfg = ConfigBuilder::default()
        .with_custom_h2_tls_ingress_with_http2_options(vec![service], http2)
        .build();
    TestServer::start_with_bound_upstreams(&mut cfg)
}

/// Starts the h2 upstream and a proxy with an HTTP/2 TLS listener in front
/// of it.
pub fn start_h2_upstream_and_proxy() -> (H2Upstream, TestServer) {
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true));
    (upstream, srv)
}

/// The HTTP/1.1 echo upstream's view of one forwarded request.
pub struct ForwardedRequest {
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl ForwardedRequest {
    /// Parses the JSON body that the HTTP/1.1 echo upstream returns.
    pub fn from_echo(echo: &[u8]) -> Self {
        let echo: serde_json::Value = serde_json::from_slice(echo).expect("the echo must be JSON");
        Self {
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

    /// The header names in the order the upstream received them.
    pub fn header_names(&self) -> Vec<&str> {
        self.headers.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// Every value of the header `name`, in the order the upstream received
    /// them.
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// The `name: value` lines of an h2 upstream echo body.
pub fn echo_lines(body: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(body)
        .lines()
        .map(str::to_string)
        .collect()
}

/// The request pseudo-headers for a raw GET to `path` on `authority`.
pub fn get_pseudo_headers<'a>(authority: &'a str, path: &'a str) -> Vec<(&'a str, &'a str)> {
    pseudo_headers("GET", authority, path)
}

/// The request pseudo-headers for a raw POST to `path` on `authority`.
pub fn post_pseudo_headers<'a>(authority: &'a str, path: &'a str) -> Vec<(&'a str, &'a str)> {
    pseudo_headers("POST", authority, path)
}

fn pseudo_headers<'a>(
    method: &'a str,
    authority: &'a str,
    path: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        (":method", method),
        (":scheme", "https"),
        (":authority", authority),
        (":path", path),
    ]
}
