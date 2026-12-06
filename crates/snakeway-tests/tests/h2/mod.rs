mod abuse;
mod end_to_end;
mod flow_control;
mod framing;
mod goaway;
mod grpc;
mod normalization;
mod reset;
mod streams;
mod windows;

use confval::source::Located;
use snakeway::testing_api::conf::types::{Http2Spec, ServiceRouteSpec, ServiceSpec};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::h2_raw::{FRAME_GOAWAY, FRAME_RST_STREAM, RawH2};
use std::time::Duration;

/// The exchange budget for tests that do not wait on a configured value.
pub const H2_TIMEOUT: Duration = Duration::from_secs(3);

/// The HTTP/2 PROTOCOL_ERROR error code.
pub const PROTOCOL_ERROR: u32 = 0x1;

/// The HTTP/2 REFUSED_STREAM error code.
pub const REFUSED_STREAM: u32 = 0x7;

/// One frame as the raw writer reads it: type, flags, stream id, payload.
pub type RawFrame = (u8, u8, u32, Vec<u8>);

/// A service that routes every path on the test host to one upstream on
/// `port`.
pub fn upstream_service(port: u16, use_tls: bool) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached("h2".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached("/".to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(ConfigBuilder::make_tcp_upstream(
            port as i64,
            use_tls,
        ))],
        ..Default::default()
    }
}

/// Starts a proxy with an HTTP/2 TLS listener in front of `service`, with the
/// given HTTP/2 options.
pub fn start_h2_proxy(service: ServiceSpec, http2: Option<Http2Spec>) -> TestServer {
    let mut cfg = ConfigBuilder::default()
        .with_custom_h2_tls_ingress_and_options(vec![service], http2)
        .build();
    TestServer::start_with_bound_upstreams(&mut cfg)
}

/// The `name: value` lines of an echo body.
pub fn echo_lines(body: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(body)
        .lines()
        .map(str::to_string)
        .collect()
}

/// How the server ended a stream or the connection that a raw client opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawEnd {
    StreamReset {
        stream_id: u32,
        error_code: u32,
    },
    GoAway {
        last_stream_id: u32,
        error_code: u32,
    },
    Closed,
    TimedOut,
}

/// Reads frames until the server resets a stream, sends GOAWAY, closes the
/// connection, or the read timeout passes.
pub fn read_until_end(raw: &mut RawH2) -> RawEnd {
    while let Some((kind, _, stream_id, payload)) = raw.read_frame() {
        match kind {
            FRAME_RST_STREAM => {
                return RawEnd::StreamReset {
                    stream_id,
                    error_code: be_u32(&payload[0..4]),
                };
            }
            FRAME_GOAWAY => {
                return RawEnd::GoAway {
                    last_stream_id: be_u32(&payload[0..4]) & 0x7fff_ffff,
                    error_code: be_u32(&payload[4..8]),
                };
            }
            _ => {}
        }
    }
    if raw.peer_closed() {
        RawEnd::Closed
    } else {
        RawEnd::TimedOut
    }
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("four bytes"))
}

/// Reads frames until `done` accepts the frames read so far, or the
/// connection ends. Returns every frame read.
pub fn read_frames_until(raw: &mut RawH2, done: impl Fn(&[RawFrame]) -> bool) -> Vec<RawFrame> {
    let mut frames = Vec::new();
    while !done(&frames) {
        let Some(frame) = raw.read_frame() else {
            break;
        };
        frames.push(frame);
    }
    frames
}

/// The request pseudo-headers for a raw GET to `path` on `authority`.
pub fn raw_get<'a>(authority: &'a str, path: &'a str) -> Vec<(&'a str, &'a str)> {
    raw_request("GET", authority, path)
}

/// The request pseudo-headers for a raw POST to `path` on `authority`.
pub fn raw_post<'a>(authority: &'a str, path: &'a str) -> Vec<(&'a str, &'a str)> {
    raw_request("POST", authority, path)
}

fn raw_request<'a>(method: &'a str, authority: &'a str, path: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        (":method", method),
        (":scheme", "https"),
        (":authority", authority),
        (":path", path),
    ]
}
