use super::{
    H2_TIMEOUT, REFUSED_STREAM, RawFrame, raw_get, read_frames_until, start_h2_proxy,
    upstream_service,
};
use confval::source::Located;
use snakeway::testing_api::conf::types::Http2Spec;
use snakeway_tests::harness::h2_raw::{
    FLAG_END_STREAM, FRAME_DATA, FRAME_HEADERS, FRAME_RST_STREAM, RawH2,
};
use snakeway_tests::harness::upstream::start_h2_tls_upstream;

const MAX_CONCURRENT_STREAMS: i64 = 2;
const HELD_STREAMS: [u32; 2] = [1, 3];
const EXTRA_STREAM: u32 = 5;

/// The HPACK encoding of `:status: 200`, the static table entry 8.
const STATUS_200: u8 = 0x88;

fn is_reset(frame: &RawFrame, stream_id: u32) -> bool {
    frame.0 == FRAME_RST_STREAM && frame.2 == stream_id
}

fn is_ok_head(frame: &RawFrame, stream_id: u32) -> bool {
    frame.0 == FRAME_HEADERS && frame.2 == stream_id && frame.3.first() == Some(&STATUS_200)
}

fn is_last_data(frame: &RawFrame, stream_id: u32) -> bool {
    frame.0 == FRAME_DATA && frame.2 == stream_id && frame.1 & FLAG_END_STREAM != 0
}

/// With `max_concurrent_streams` set to 2, a client that ignores the limit
/// and opens a third stream while two are held open gets REFUSED_STREAM on
/// the third. The upstream never sees it, and the two held streams complete
/// after the upstream releases them. The raw writer is required, because
/// the crate client queues the third stream locally.
#[test]
fn stream_past_max_concurrent_streams_is_refused() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let http2 = Http2Spec {
        max_concurrent_streams: Some(Located::detached(MAX_CONCURRENT_STREAMS)),
        ..Default::default()
    };
    let srv = start_h2_proxy(upstream_service(upstream.port(), true), Some(http2));
    let authority = srv.https_addr().to_string();
    let mut raw = RawH2::connect(srv.https_addr(), H2_TIMEOUT);
    for stream_id in HELD_STREAMS.into_iter().chain([EXTRA_STREAM]) {
        raw.send_headers(stream_id, &raw_get(&authority, "/hold"), true);
    }
    assert!(upstream.wait_until_parked(2, H2_TIMEOUT));
    let before_release = read_frames_until(&mut raw, |frames| {
        frames.iter().any(|f| is_reset(f, EXTRA_STREAM))
            && HELD_STREAMS
                .iter()
                .all(|&id| frames.iter().any(|f| is_ok_head(f, id)))
    });

    // Act
    upstream.release_held();

    // Assert
    let resets = before_release
        .iter()
        .filter(|f| f.0 == FRAME_RST_STREAM)
        .map(|f| (f.2, f.3.clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        resets,
        vec![(EXTRA_STREAM, REFUSED_STREAM.to_be_bytes().to_vec())]
    );
    assert_eq!(upstream.streams_accepted(), 2);
    let after_release = read_frames_until(&mut raw, |frames| {
        HELD_STREAMS
            .iter()
            .all(|&id| frames.iter().any(|f| is_last_data(f, id)))
    });
    for id in HELD_STREAMS {
        let data = after_release
            .iter()
            .find(|f| is_last_data(f, id))
            .map(|f| f.3.clone());
        assert_eq!(data, Some(b"released".to_vec()), "stream {id}");
    }
    assert_eq!(upstream.wait_for_streams_completed(2, H2_TIMEOUT), 2);
}
