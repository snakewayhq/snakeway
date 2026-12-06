use super::{
    H2_TIMEOUT, RawEnd, raw_get, raw_post, read_frames_until, read_until_end, start_h2_proxy,
    upstream_service,
};
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{
    FLAG_ACK, FLAG_END_STREAM, FRAME_DATA, FRAME_HEADERS, FRAME_SETTINGS, RawH2,
};
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};

/// The HTTP/2 FRAME_SIZE_ERROR error code.
const FRAME_SIZE_ERROR: u32 = 0x6;

/// The default SETTINGS_MAX_FRAME_SIZE.
const DEFAULT_MAX_FRAME_SIZE: usize = 16_384;

/// How many SETTINGS frames the flood sends.
const SETTINGS_FLOOD: usize = 10_000;

fn start() -> (H2Upstream, TestServer) {
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    (upstream, srv)
}

/// Sends a GET on a new connection and returns its status and body, which
/// proves the listener still serves.
fn fresh_get(srv: &TestServer) -> (http::StatusCode, Vec<u8>) {
    let client = H2Client::connect(srv.https_addr());
    let stream = client.get("/", srv.https_addr());
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    (status, stream.body(H2_TIMEOUT).to_vec())
}

/// A client that sends junk in place of the connection preface gets the
/// server SETTINGS and then a closed connection, with no GOAWAY. The
/// listener keeps serving. This pins Pingora behavior through Snakeway
/// config.
#[test]
fn bad_preface_closes_the_connection() {
    // Arrange
    let (upstream, srv) = start();

    // Act
    let mut raw = RawH2::connect_with_bad_preface(srv.https_addr(), H2_TIMEOUT);

    // Assert
    assert_eq!(read_until_end(&mut raw), RawEnd::Closed);
    assert_eq!(fresh_get(&srv), (http::StatusCode::OK, b"ok".to_vec()));
    assert_eq!(upstream.streams_accepted(), 1);
}

/// A frame larger than the default maximum frame size is a connection
/// error: the proxy sends GOAWAY with FRAME_SIZE_ERROR. The listener keeps
/// serving. This pins Pingora behavior through Snakeway config.
#[test]
fn oversized_frame_gets_a_frame_size_error_goaway() {
    // Arrange
    let (_upstream, srv) = start();
    let authority = srv.https_addr().to_string();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    raw.send_headers(1, &raw_post(&authority, "/echo"), false);

    // Act
    raw.write_frame(FRAME_DATA, 0, 1, &vec![b'x'; DEFAULT_MAX_FRAME_SIZE + 1]);

    // Assert
    assert_eq!(
        read_until_end(&mut raw),
        RawEnd::GoAway {
            last_stream_id: 1,
            error_code: FRAME_SIZE_ERROR
        }
    );
    assert_eq!(fresh_get(&srv), (http::StatusCode::OK, b"ok".to_vec()));
}

/// A flood of SETTINGS frames is not a connection error. The proxy
/// acknowledges every one, and a request on the same connection still gets
/// its response. This pins Pingora behavior through Snakeway config.
#[test]
fn settings_flood_is_acknowledged_and_the_connection_keeps_serving() {
    // Arrange
    let (_upstream, srv) = start();
    let authority = srv.https_addr().to_string();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    raw.flood_settings(SETTINGS_FLOOD);

    // Act
    raw.send_headers(1, &raw_get(&authority, "/"), true);

    // Assert
    let frames = read_frames_until(&mut raw, |frames| {
        frames
            .iter()
            .any(|f| f.0 == FRAME_DATA && f.2 == 1 && f.1 & FLAG_END_STREAM != 0)
    });
    let acks = frames
        .iter()
        .filter(|f| f.0 == FRAME_SETTINGS && f.1 & FLAG_ACK != 0)
        .count();
    assert_eq!(acks, SETTINGS_FLOOD + 1);
    assert!(frames.iter().any(|f| f.0 == FRAME_HEADERS && f.2 == 1));
    let body = frames
        .iter()
        .filter(|f| f.0 == FRAME_DATA && f.2 == 1)
        .flat_map(|f| f.3.clone())
        .collect::<Vec<_>>();
    assert_eq!(body, b"ok");
}
