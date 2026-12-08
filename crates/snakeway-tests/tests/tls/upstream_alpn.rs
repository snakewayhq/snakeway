use confval::source::Located;
use futures_util::{SinkExt, StreamExt};
use snakeway::testing_api::conf::types::{ServiceRouteSpec, ServiceSpec};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::upstream::{AlpnRecordingUpstream, start_alpn_recording_upstream};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(3);

/// A service that routes every path to the TLS upstream on `port`. A
/// websocket route cannot sit on an HTTP/2 listener, so the HTTP/2 control
/// turns it off.
fn upstream_service(port: u16, enable_websocket: bool) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached("alpn".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached("/".to_string()),
            enable_websocket: Located::detached(enable_websocket),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(ConfigBuilder::make_tcp_upstream(
            port as i64,
            true,
        ))],
        ..Default::default()
    }
}

/// Opens a websocket through the plain listener, sends one message, and
/// returns the echo.
fn websocket_echo(srv: &TestServer) -> String {
    let url = format!(
        "ws://{}/ws",
        srv.base_url()
            .as_str()
            .trim_start_matches("http://")
            .trim_end_matches('/')
    );
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(async {
        let (mut socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .expect("the websocket must connect");
        socket
            .send(Message::Text("ping".into()))
            .await
            .expect("the message must send");
        let echo = socket
            .next()
            .await
            .expect("the echo must arrive")
            .expect("the echo must be a message");
        echo.into_text().expect("the echo must be text").to_string()
    })
}

fn negotiated(upstream: &AlpnRecordingUpstream) -> Vec<Option<Vec<u8>>> {
    upstream.wait_for_negotiated(1, EXCHANGE_TIMEOUT)
}

/// An HTTP/1.1 upgrade request reaches an upstream that offers h2 over
/// http/1.1, because upgrade is an HTTP/1.1 mechanism. This pins Pingora
/// behavior through Snakeway config.
#[test]
fn websocket_upgrade_reaches_an_h2_capable_upstream_over_http_1_1() {
    // Arrange
    let upstream = start_alpn_recording_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_custom_ingress(vec![upstream_service(upstream.port(), true)])
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);

    // Act
    let echo = websocket_echo(&srv);

    // Assert
    assert_eq!(echo, "ping");
    assert_eq!(negotiated(&upstream), vec![Some(b"http/1.1".to_vec())]);
}

/// The same upstream negotiates h2 for an HTTP/2 client request, so the
/// upgrade test above proves a choice and not an upstream without h2.
#[test]
fn h2_request_reaches_the_same_upstream_over_h2() {
    // Arrange
    let upstream = start_alpn_recording_upstream();
    let mut cfg = ConfigBuilder::default()
        .with_custom_h2_tls_ingress(vec![upstream_service(upstream.port(), false)])
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let client = H2Client::connect(srv.https_addr());
    let stream = client.get("/", srv.https_addr());

    // Act
    let head = stream.response(EXCHANGE_TIMEOUT);

    // Assert
    let (status, _) = head.expect("the response head must arrive");
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(&stream.body(EXCHANGE_TIMEOUT)[..], b"ok");
    assert_eq!(negotiated(&upstream), vec![Some(b"h2".to_vec())]);
}
