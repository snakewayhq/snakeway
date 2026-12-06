use super::{H2_TIMEOUT, get_pseudo_headers, post_pseudo_headers, start_h2_upstream_and_proxy};
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_client::H2Client;
use snakeway_tests::harness::h2_raw::{
    FLAG_ACK, FRAME_DATA, FRAME_HEADERS, FRAME_SETTINGS, RawH2, ServerEnding,
};
use snakeway_tests::harness::panics::panics_so_far;

/// The default SETTINGS_MAX_FRAME_SIZE.
const DEFAULT_MAX_FRAME_BYTES: usize = 16_384;

/// How many SETTINGS frames the flood sends.
const SETTINGS_FLOOD: usize = 10_000;

/// Sends a GET on a new connection and returns its status and body, which
/// proves the listener still serves.
fn get_on_a_new_connection(srv: &TestServer) -> (http::StatusCode, Vec<u8>) {
    let client = H2Client::connect(srv.https_addr());
    let stream = client.get("/", srv.https_addr());
    let (status, _) = stream
        .response(H2_TIMEOUT)
        .expect("the response head must arrive");
    (status, stream.body(H2_TIMEOUT).to_vec())
}

/// A client that sends junk in place of the connection preface gets the
/// server SETTINGS and then a closed connection, with no GOAWAY. Nothing
/// panics, and the listener keeps serving. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn bad_preface_closes_the_connection() {
    // Arrange
    let (upstream, srv) = start_h2_upstream_and_proxy();
    let panics_before = panics_so_far();

    // Act
    let mut raw = RawH2::connect_with_bad_preface(srv.https_addr(), H2_TIMEOUT);

    // Assert
    let frames = raw.read_frames_until(|_| false);
    assert!(raw.peer_closed());
    assert_eq!(
        frames
            .iter()
            .map(|f| (f.kind, f.has_flag(FLAG_ACK)))
            .collect::<Vec<_>>(),
        vec![(FRAME_SETTINGS, false)]
    );
    assert_eq!(
        get_on_a_new_connection(&srv),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(upstream.streams_accepted(), 1);
    assert_eq!(panics_so_far(), panics_before);
}

/// A frame larger than the default maximum frame size is a connection
/// error: the proxy sends GOAWAY with FRAME_SIZE_ERROR. Nothing panics, and
/// the listener keeps serving. This pins Pingora behavior through Snakeway
/// config.
#[test]
fn oversized_frame_gets_a_frame_size_error_goaway() {
    // Arrange
    let (_upstream, srv) = start_h2_upstream_and_proxy();
    let panics_before = panics_so_far();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    raw.send_headers(1, &post_pseudo_headers(srv.https_addr(), "/echo"), false);

    // Act
    raw.write_frame(FRAME_DATA, 0, 1, &vec![b'x'; DEFAULT_MAX_FRAME_BYTES + 1]);

    // Assert
    assert_eq!(
        raw.read_until_server_ends(),
        ServerEnding::GoAway {
            last_stream_id: 1,
            reason: h2::Reason::FRAME_SIZE_ERROR
        }
    );
    assert_eq!(
        get_on_a_new_connection(&srv),
        (http::StatusCode::OK, b"ok".to_vec())
    );
    assert_eq!(panics_so_far(), panics_before);
}

/// A flood of SETTINGS frames is not a connection error. The proxy
/// acknowledges every one, nothing panics, and a request on the same
/// connection still gets its response. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn settings_flood_is_acknowledged_and_the_connection_keeps_serving() {
    // Arrange
    let (_upstream, srv) = start_h2_upstream_and_proxy();
    let panics_before = panics_so_far();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    raw.flood_settings(SETTINGS_FLOOD);

    // Act
    raw.send_headers(1, &get_pseudo_headers(srv.https_addr(), "/"), true);

    // Assert
    let frames = raw.read_frames_until(|frames| frames.iter().any(|f| f.ends_data_on(1)));
    let acks = frames
        .iter()
        .filter(|f| f.kind == FRAME_SETTINGS && f.has_flag(FLAG_ACK))
        .count();
    assert_eq!(acks, SETTINGS_FLOOD + 1);
    assert!(
        frames
            .iter()
            .any(|f| f.kind == FRAME_HEADERS && f.stream_id == 1)
    );
    let body = frames
        .iter()
        .filter(|f| f.kind == FRAME_DATA && f.stream_id == 1)
        .flat_map(|f| f.payload.clone())
        .collect::<Vec<_>>();
    assert_eq!(body, b"ok");
    assert_eq!(panics_so_far(), panics_before);
}
