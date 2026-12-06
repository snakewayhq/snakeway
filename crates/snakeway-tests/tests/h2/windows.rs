use super::{
    H2_TIMEOUT, RawEnd, RawFrame, raw_post, read_frames_until, read_until_end, start_h2_proxy,
    upstream_service,
};
use confval::source::Located;
use snakeway::testing_api::conf::types::Http2Spec;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{FLAG_ACK, FRAME_SETTINGS, FRAME_WINDOW_UPDATE, RawH2};
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};

const STREAM_WINDOW: u32 = 1024;
const CONNECTION_WINDOW: u32 = 1024 * 1024;

/// The default HTTP/2 window both peers start with.
const DEFAULT_WINDOW: u32 = 65_535;

/// The SETTINGS_INITIAL_WINDOW_SIZE identifier.
const SETTINGS_INITIAL_WINDOW_SIZE: u16 = 0x4;

/// The HTTP/2 FLOW_CONTROL_ERROR error code.
const FLOW_CONTROL_ERROR: u32 = 0x3;

fn start(http2: Http2Spec) -> (H2Upstream, TestServer) {
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), Some(http2));
    (upstream, srv)
}

fn stream_window_spec() -> Http2Spec {
    Http2Spec {
        initial_window_size: Some(Located::detached(i64::from(STREAM_WINDOW))),
        ..Default::default()
    }
}

fn connection_window_spec() -> Http2Spec {
    Http2Spec {
        initial_connection_window_size: Some(Located::detached(i64::from(CONNECTION_WINDOW))),
        ..Default::default()
    }
}

/// The id and value pairs of the first non-ACK SETTINGS frame.
fn server_settings(frames: &[RawFrame]) -> Vec<(u16, u32)> {
    frames
        .iter()
        .find(|f| f.0 == FRAME_SETTINGS && f.1 & FLAG_ACK == 0)
        .map(|f| {
            f.3.as_chunks::<6>()
                .0
                .iter()
                .map(|[a, b, c, d, e, g]| {
                    (
                        u16::from_be_bytes([*a, *b]),
                        u32::from_be_bytes([*c, *d, *e, *g]),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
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
/// FLOW_CONTROL_ERROR stream reset.
#[test]
fn initial_window_size_is_advertised_and_enforced() {
    // Arrange
    let (_upstream, srv) = start(stream_window_spec());
    let authority = srv.https_addr().to_string();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    let settings = server_settings(&read_frames_until(&mut raw, |frames| {
        !server_settings(frames).is_empty()
    }));
    raw.write_frame(FRAME_SETTINGS, FLAG_ACK, 0, &[]);
    raw.send_headers(1, &raw_post(&authority, "/echo"), false);

    // Act
    raw.send_data(1, &vec![b'x'; STREAM_WINDOW as usize + 1], false);

    // Assert
    assert!(settings.contains(&(SETTINGS_INITIAL_WINDOW_SIZE, STREAM_WINDOW)));
    assert_eq!(
        read_until_end(&mut raw),
        RawEnd::StreamReset {
            stream_id: 1,
            error_code: FLOW_CONTROL_ERROR
        }
    );
}

/// An upload 64 times larger than the configured stream window completes,
/// because the proxy opens the window again as it forwards the body.
#[test]
fn upload_larger_than_the_stream_window_completes() {
    // Arrange
    let (upstream, srv) = start(stream_window_spec());
    let size = STREAM_WINDOW as usize * 64;

    // Act
    let status = upload(&srv, size);

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(upstream.stream_body_bytes(), vec![size as u64]);
}

/// The configured `initial_connection_window_size` is advertised as a
/// WINDOW_UPDATE on the connection that raises the default window to it.
#[test]
fn initial_connection_window_size_is_advertised() {
    // Arrange
    let (_upstream, srv) = start(connection_window_spec());
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);

    // Act
    let frames = read_frames_until(&mut raw, |frames| {
        frames
            .iter()
            .any(|f| f.0 == FRAME_WINDOW_UPDATE && f.2 == 0)
    });

    // Assert
    let increment = frames
        .iter()
        .find(|f| f.0 == FRAME_WINDOW_UPDATE && f.2 == 0)
        .map(|f| u32::from_be_bytes([f.3[0], f.3[1], f.3[2], f.3[3]]));
    assert_eq!(increment, Some(CONNECTION_WINDOW - DEFAULT_WINDOW));
}

/// An upload twice the configured connection window completes, because the
/// proxy opens the connection window again as it forwards the body.
#[test]
fn upload_larger_than_the_connection_window_completes() {
    // Arrange
    let (upstream, srv) = start(connection_window_spec());
    let size = CONNECTION_WINDOW as usize * 2;

    // Act
    let status = upload(&srv, size);

    // Assert
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(upstream.stream_body_bytes(), vec![size as u64]);
}
