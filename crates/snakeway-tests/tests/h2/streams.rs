use super::{H2_TIMEOUT, get_pseudo_headers, start_h2_proxy_with_http2_options, upstream_service};
use confval::source::Located;
use snakeway::testing_api::conf::types::Http2Spec;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_raw::{RawH2, ServerEnding};
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};

const MAX_CONCURRENT_STREAMS: i64 = 2;
const HELD_STREAMS: [u32; 2] = [1, 3];
const EXTRA_STREAM: u32 = 5;

/// Starts a proxy with `max_concurrent_streams` set to 2 in front of the h2
/// upstream, and opens two streams that the upstream holds.
fn hold_streams_at_the_limit() -> (H2Upstream, TestServer, RawH2) {
    let upstream = start_h2_tls_upstream();
    let http2 = Http2Spec {
        max_concurrent_streams: Some(Located::detached(MAX_CONCURRENT_STREAMS)),
        ..Default::default()
    };
    let srv = start_h2_proxy_with_http2_options(upstream_service(upstream.port(), true), http2);
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    for stream_id in HELD_STREAMS {
        raw.send_headers(
            stream_id,
            &get_pseudo_headers(srv.https_addr(), "/hold"),
            true,
        );
    }
    assert_eq!(upstream.wait_for_streams_parked(2, H2_TIMEOUT), 2);
    (upstream, srv, raw)
}

/// Opens a third stream past the limit.
fn open_extra_stream(raw: &mut RawH2, srv: &TestServer) {
    raw.send_headers(
        EXTRA_STREAM,
        &get_pseudo_headers(srv.https_addr(), "/"),
        true,
    );
}

/// Opens a third stream past the limit and waits for its refusal.
fn refuse_extra_stream(raw: &mut RawH2, srv: &TestServer) {
    open_extra_stream(raw, srv);
    let ending = raw.read_until_server_ends();
    assert!(
        matches!(
            ending,
            ServerEnding::StreamReset {
                stream_id: EXTRA_STREAM,
                ..
            }
        ),
        "the third stream must be refused first: {ending:?}"
    );
}

/// With `max_concurrent_streams` set to 2, a client that ignores the limit
/// and opens a third stream while two are held open gets REFUSED_STREAM on
/// the third, and the upstream never sees it. The raw writer is required,
/// because the crate client queues the third stream locally. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn stream_past_max_concurrent_streams_is_refused() {
    // Arrange
    let (upstream, srv, mut raw) = hold_streams_at_the_limit();

    // Act
    open_extra_stream(&mut raw, &srv);

    // Assert
    assert_eq!(
        raw.read_until_server_ends(),
        ServerEnding::StreamReset {
            stream_id: EXTRA_STREAM,
            reason: h2::Reason::REFUSED_STREAM
        }
    );
    assert_eq!(upstream.streams_accepted(), 2);
}

/// The two streams held at the limit complete after the upstream releases
/// them, although a third stream was refused in between.
#[test]
fn held_streams_complete_after_a_refused_stream() {
    // Arrange
    let (upstream, srv, mut raw) = hold_streams_at_the_limit();
    refuse_extra_stream(&mut raw, &srv);

    // Act
    upstream.release_held();

    // Assert
    let frames = raw.read_frames_until(|frames| {
        HELD_STREAMS
            .iter()
            .all(|&id| frames.iter().any(|f| f.ends_data_on(id)))
    });
    for id in HELD_STREAMS {
        let data = frames
            .iter()
            .find(|f| f.ends_data_on(id))
            .map(|f| f.payload.clone());
        assert_eq!(data, Some(b"released".to_vec()), "stream {id}");
    }
    assert_eq!(upstream.wait_for_streams_completed(2, H2_TIMEOUT), 2);
    assert_eq!(upstream.streams_accepted(), 2);
}
