use super::{H2_TIMEOUT, post_pseudo_headers, start_h2_proxy_with_http2_options, upstream_service};
use confval::source::Located;
use snakeway::testing_api::conf::types::Http2Spec;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{
    FLAG_ACK, FRAME_SETTINGS, FRAME_WINDOW_UPDATE, RawFrame, RawH2, ServerEnding,
};
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};

const STREAM_WINDOW: u32 = 1024;
const CONNECTION_WINDOW: u32 = 1024 * 1024;

/// A connection window below the protocol default.
const SMALL_CONNECTION_WINDOW: u32 = 1000;

/// A stream window large enough that only the connection window limits.
const LARGE_STREAM_WINDOW: u32 = 1024 * 1024;

/// The default HTTP/2 window both peers start with.
const DEFAULT_WINDOW: u32 = 65_535;

/// The default maximum frame size.
const MAX_FRAME_BYTES: usize = 16_384;

/// The SETTINGS_INITIAL_WINDOW_SIZE identifier.
const SETTINGS_INITIAL_WINDOW_SIZE: u16 = 0x4;

fn start_with_windows(http2: Http2Spec) -> (H2Upstream, TestServer) {
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy_with_http2_options(upstream_service(upstream.port(), true), http2);
    (upstream, srv)
}

fn window_spec(stream_window: Option<u32>, connection_window: Option<u32>) -> Http2Spec {
    Http2Spec {
        initial_window_size: stream_window.map(|w| Located::detached(i64::from(w))),
        initial_connection_window_size: connection_window.map(|w| Located::detached(i64::from(w))),
        ..Default::default()
    }
}

fn is_server_settings(frame: &RawFrame) -> bool {
    frame.kind == FRAME_SETTINGS && !frame.has_flag(FLAG_ACK)
}

fn is_connection_window_update(frame: &RawFrame) -> bool {
    frame.kind == FRAME_WINDOW_UPDATE && frame.stream_id == 0
}

/// Reads the server SETTINGS, acknowledges them so they take effect, and
/// opens a POST on stream 1. Returns the server SETTINGS entries.
fn open_post_after_settings(raw: &mut RawH2, srv: &TestServer) -> Vec<(u16, u32)> {
    let frames = raw.read_frames_until(|frames| frames.iter().any(is_server_settings));
    raw.write_frame(FRAME_SETTINGS, FLAG_ACK, 0, &[]);
    raw.send_headers(1, &post_pseudo_headers(srv.https_addr(), "/echo"), false);
    frames
        .iter()
        .find(|f| is_server_settings(f))
        .map(RawFrame::settings)
        .unwrap_or_default()
}

/// Sends `size` bytes of DATA on stream 1 in frames no larger than the
/// default maximum frame size.
fn send_data_in_frames(raw: &mut RawH2, size: usize) {
    let body = vec![b'x'; size];
    for frame in body.chunks(MAX_FRAME_BYTES) {
        raw.send_data(1, frame, false);
    }
}

/// Uploads `size` bytes over HTTP/2 to the echo path and returns the status.
fn upload(srv: &TestServer, size: usize) -> http::StatusCode {
    let client = H2Client::connect(srv.https_addr());
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri(format!("https://{}/echo", srv.https_addr()))
        .body(())
        .expect("the request must build");
    let stream = client.request(request, false);
    stream.send_body(&vec![b'u'; size], true);
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    status
}

/// The configured `initial_window_size` is advertised in SETTINGS and
/// enforced: a DATA frame one byte larger than the stream window gets a
/// FLOW_CONTROL_ERROR stream reset. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn initial_window_size_is_advertised_and_enforced() {
    // Arrange
    let (_upstream, srv) = start_with_windows(window_spec(Some(STREAM_WINDOW), None));
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let settings = open_post_after_settings(&mut raw, &srv);

    // Act
    raw.send_data(1, &vec![b'x'; STREAM_WINDOW as usize + 1], false);

    // Assert
    assert!(settings.contains(&(SETTINGS_INITIAL_WINDOW_SIZE, STREAM_WINDOW)));
    assert_eq!(
        raw.read_until_server_ends(),
        ServerEnding::StreamReset {
            stream_id: 1,
            reason: h2::Reason::FLOW_CONTROL_ERROR
        }
    );
}

/// An upload 64 times larger than the configured stream window completes,
/// because the proxy opens the window again as it forwards the body.
#[test]
fn upload_larger_than_the_stream_window_completes() {
    // Arrange
    let (upstream, srv) = start_with_windows(window_spec(Some(STREAM_WINDOW), None));
    let size = STREAM_WINDOW as usize * 64;

    // Act
    let status = upload(&srv, size);

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(upstream.stream_body_bytes(), vec![size as u64]);
}

/// The configured `initial_connection_window_size` is advertised as a
/// WINDOW_UPDATE on the connection that raises the default window to it.
/// This pins Pingora behavior through Snakeway config.
#[test]
fn initial_connection_window_size_is_advertised() {
    // Arrange
    let (_upstream, srv) = start_with_windows(window_spec(None, Some(CONNECTION_WINDOW)));
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);

    // Act
    let frames = raw.read_frames_until(|frames| frames.iter().any(is_connection_window_update));

    // Assert
    let increment = frames
        .iter()
        .find(|f| is_connection_window_update(f))
        .map(RawFrame::window_increment);
    assert_eq!(increment, Some(CONNECTION_WINDOW - DEFAULT_WINDOW));
}

/// An upload twice the configured connection window completes, because the
/// proxy opens the connection window again as it forwards the body.
#[test]
fn upload_larger_than_the_connection_window_completes() {
    // Arrange
    let (upstream, srv) = start_with_windows(window_spec(None, Some(CONNECTION_WINDOW)));
    let size = CONNECTION_WINDOW as usize * 2;

    // Act
    let status = upload(&srv, size);

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(upstream.stream_body_bytes(), vec![size as u64]);
}

/// HTTP/2 can only raise the connection window, so a configured window below
/// 65535 bytes leaves the first 65535 bytes open. After the client uses them,
/// the proxy refills the window only to the configured size, and a client
/// that sends more gets a FLOW_CONTROL_ERROR connection error. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn connection_window_below_the_default_applies_after_the_first_window() {
    // Arrange
    let (_upstream, srv) = start_with_windows(window_spec(
        Some(LARGE_STREAM_WINDOW),
        Some(SMALL_CONNECTION_WINDOW),
    ));
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    open_post_after_settings(&mut raw, &srv);
    send_data_in_frames(&mut raw, DEFAULT_WINDOW as usize);
    let refill = raw
        .read_frames_until(|frames| frames.iter().any(is_connection_window_update))
        .iter()
        .find(|f| is_connection_window_update(f))
        .map(RawFrame::window_increment);

    // Act
    send_data_in_frames(&mut raw, SMALL_CONNECTION_WINDOW as usize + 1);

    // Assert
    assert_eq!(refill, Some(SMALL_CONNECTION_WINDOW));
    assert_eq!(
        raw.read_until_server_ends(),
        ServerEnding::GoAway {
            last_stream_id: 1,
            reason: h2::Reason::FLOW_CONTROL_ERROR
        }
    );
}
