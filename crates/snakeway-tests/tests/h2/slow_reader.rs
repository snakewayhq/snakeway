use super::{H2_TIMEOUT, get_pseudo_headers, start_h2_upstream_and_proxy};
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_raw::{FRAME_DATA, RawFrame, RawH2, STREAM_ID_MASK};
use snakeway_tests::harness::upstream::{H2Upstream, LARGE_RESPONSE_BYTES};
use std::time::Duration;

/// The default HTTP/2 stream and connection window a client starts with.
const DEFAULT_WINDOW: u64 = 65_535;

/// The receive window Pingora opens on its upstream HTTP/2 connections when
/// no window is configured for the upstream. It bounds what the proxy takes
/// from the upstream for a client that does not read.
const PINGORA_UPSTREAM_WINDOW: u64 = 8 * 1024 * 1024;

/// How long the upstream send count must stay the same to count as a
/// stall. This is a fixed observation window, not a configured value.
const STALL_QUIET: Duration = Duration::from_millis(250);

/// The exchange budget for the 16 MiB response.
const LARGE_TRANSFER_TIMEOUT: Duration = Duration::from_secs(10);

fn data_bytes(frames: &[RawFrame]) -> u64 {
    frames
        .iter()
        .filter(|f| f.kind == FRAME_DATA && f.stream_id == 1)
        .map(|f| f.payload.len() as u64)
        .sum()
}

fn request_large_response(raw: &mut RawH2, srv: &TestServer) {
    raw.send_headers(1, &get_pseudo_headers(srv.https_addr(), "/large"), true);
}

/// Opens the stream and connection windows as far as HTTP/2 allows.
fn open_windows(raw: &mut RawH2) {
    raw.send_window_update(0, STREAM_ID_MASK);
    raw.send_window_update(1, STREAM_ID_MASK);
}

/// Starts the proxy, requests the large response, reads the default window
/// of it, and waits until the upstream send stops.
fn stall_large_response() -> (H2Upstream, TestServer, RawH2, u64) {
    let (upstream, srv) = start_h2_upstream_and_proxy();
    let mut raw = RawH2::connect(srv.https_addr(), LARGE_TRANSFER_TIMEOUT);
    request_large_response(&mut raw, &srv);
    let received = data_bytes(&raw.read_frames_until(|f| data_bytes(f) >= DEFAULT_WINDOW));
    upstream.wait_for_large_send_stall(PINGORA_UPSTREAM_WINDOW, STALL_QUIET, H2_TIMEOUT);
    (upstream, srv, raw, received)
}

/// A client that reads nothing gets only its default window of the
/// response, and the upstream send stops at the receive window Pingora
/// opens upstream, so the proxy holds a bounded amount. This pins Pingora
/// behavior through Snakeway config.
#[test]
fn slow_reader_stalls_the_upstream_send_at_the_window() {
    // Arrange
    let (upstream, srv) = start_h2_upstream_and_proxy();
    let mut raw = RawH2::connect(srv.https_addr(), LARGE_TRANSFER_TIMEOUT);

    // Act
    request_large_response(&mut raw, &srv);

    // Assert
    let received = data_bytes(&raw.read_frames_until(|f| data_bytes(f) >= DEFAULT_WINDOW));
    assert_eq!(received, DEFAULT_WINDOW);
    assert_eq!(
        upstream.wait_for_large_send_stall(PINGORA_UPSTREAM_WINDOW, STALL_QUIET, H2_TIMEOUT),
        PINGORA_UPSTREAM_WINDOW
    );
}

/// After a stalled client opens its windows, the upstream sends the rest
/// and the client receives the full body.
#[test]
fn slow_reader_receives_the_full_body_after_opening_its_window() {
    // Arrange
    let (upstream, _srv, mut raw, received) = stall_large_response();

    // Act
    open_windows(&mut raw);

    // Assert
    let rest = raw.read_frames_until(|frames| frames.iter().any(|f| f.ends_data_on(1)));
    assert_eq!(received + data_bytes(&rest), LARGE_RESPONSE_BYTES);
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.large_response_bytes_sent(), LARGE_RESPONSE_BYTES);
}
