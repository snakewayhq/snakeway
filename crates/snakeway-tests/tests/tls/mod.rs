mod alpn;
mod upstream_alpn;
mod upstream_verify;
mod version_floor;

use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::upstream::start_http_upstream;

/// Starts a proxy with a manual TLS listener in front of a plain HTTP/1.1
/// upstream, with HTTP/2 on or off.
pub fn start_tls_proxy(enable_http2: bool) -> TestServer {
    let service = ConfigBuilder::make_single_upstream_service_spec(start_http_upstream() as i64);
    let builder = if enable_http2 {
        ConfigBuilder::default().with_custom_h2_tls_ingress(vec![service])
    } else {
        ConfigBuilder::default().with_custom_tls_ingress(vec![service])
    };
    TestServer::start_with_bound_upstreams(&mut builder.build())
}

/// The port of the proxy's TLS listener.
pub fn tls_port(srv: &TestServer) -> u16 {
    srv.https_addr()
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse().ok())
        .expect("the TLS listener address must carry a port")
}
