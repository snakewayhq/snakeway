use super::{H2_TIMEOUT, RawFrame, raw_get, read_frames_until, start_h2_proxy, upstream_service};
use snakeway_tests::harness::h2_raw::{FLAG_END_STREAM, FRAME_DATA, RawH2};
use snakeway_tests::harness::upstream::{LARGE_RESPONSE_BYTES, start_h2_tls_upstream};
use std::time::Duration;

/// The default HTTP/2 stream and connection window a client starts with.
const DEFAULT_WINDOW: u64 = 65_535;

/// The receive window Pingora opens on its upstream HTTP/2 connections.
/// It is the bound on what the proxy takes from the upstream for a client
/// that does not read.
const PINGORA_UPSTREAM_WINDOW: u64 = 8 * 1024 * 1024;

/// How long the upstream send count must stay the same to count as a stall.
const STALL_QUIET: Duration = Duration::from_millis(250);

/// The largest window increment HTTP/2 allows.
const MAX_WINDOW_INCREMENT: u32 = 0x7fff_ffff;

fn data_bytes(frames: &[RawFrame]) -> u64 {
    frames
        .iter()
        .filter(|f| f.0 == FRAME_DATA && f.2 == 1)
        .map(|f| f.3.len() as u64)
        .sum()
}

/// A client that reads nothing gets only its default window of the
/// response, and the upstream send stops at the receive window Pingora
/// opens upstream, so the proxy holds a bounded amount. After the client
/// opens its window, the upstream sends the rest and the client receives
/// the full body. This pins Pingora behavior through Snakeway config.
#[test]
fn slow_reader_stalls_the_upstream_send_at_the_window() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), None);
    let authority = srv.https_addr().to_string();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    raw.send_headers(1, &raw_get(&authority, "/large"), true);
    let before = read_frames_until(&mut raw, |frames| data_bytes(frames) >= DEFAULT_WINDOW);
    let stalled_at = upstream.wait_for_send_stall(PINGORA_UPSTREAM_WINDOW, STALL_QUIET, H2_TIMEOUT);

    // Act
    raw.send_window_update(0, MAX_WINDOW_INCREMENT);
    raw.send_window_update(1, MAX_WINDOW_INCREMENT);

    // Assert
    assert_eq!(data_bytes(&before), DEFAULT_WINDOW);
    assert_eq!(stalled_at, PINGORA_UPSTREAM_WINDOW);
    let after = read_frames_until(&mut raw, |frames| {
        frames
            .iter()
            .any(|f| f.0 == FRAME_DATA && f.2 == 1 && f.1 & FLAG_END_STREAM != 0)
    });
    assert_eq!(DEFAULT_WINDOW + data_bytes(&after), LARGE_RESPONSE_BYTES);
    assert_eq!(upstream.wait_for_streams_completed(1, H2_TIMEOUT), 1);
    assert_eq!(upstream.response_bytes_sent(), LARGE_RESPONSE_BYTES);
}
