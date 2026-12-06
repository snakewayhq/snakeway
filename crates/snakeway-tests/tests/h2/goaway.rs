use super::{H2_TIMEOUT, RawFrame, raw_get, read_frames_until};
use snakeway_tests::constants::{CERT_SERVER_KEY, CERT_SERVER_PEM, TEST_HOST};
use snakeway_tests::harness::configdir::ProcessConfig;
use snakeway_tests::harness::h2_raw::{
    FLAG_ACK, FLAG_END_STREAM, FRAME_DATA, FRAME_GOAWAY, FRAME_HEADERS, FRAME_PING, RawH2,
};
use snakeway_tests::harness::process::{ProxyProcess, send_signal, wait_for_connect};
use snakeway_tests::harness::server::free_port;
use snakeway_tests::harness::upstream::start_h2_tls_upstream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DRAIN_SECONDS: u64 = 4;
const FORCE_TIMEOUT_SECONDS: u64 = 8;
const HELD_STREAM: u32 = 1;
const LATE_STREAM: u32 = 3;

/// The last stream id of the first GOAWAY in a graceful shutdown, which
/// still admits every stream.
const ANY_STREAM: u32 = 0x7fff_ffff;

/// An ingress file for an HTTP/2 TLS listener on `port` that routes every
/// path to the TLS upstream on `upstream_port`.
fn h2_ingress_hcl(port: u16, upstream_port: u16) -> String {
    format!(
        "bind {{\n  interface    = \"127.0.0.1\"\n  port         = {port}\n  enable_http2 = true\n\n  tls {{\n    mode = \"manual\"\n    cert = \"{CERT_SERVER_PEM}\"\n    key  = \"{CERT_SERVER_KEY}\"\n  }}\n}}\n\
         \nservices = [\n  {{\n    name = \"h2\"\n\
         \n    routes = [\n      {{\n        hosts = [\"{TEST_HOST}\"]\n        path  = \"/\"\n      }}\n    ]\n\
         \n    upstreams = [\n      {{\n        weight = 1\n        endpoint = {{\n          host = \"127.0.0.1\"\n          port = {upstream_port}\n          tls = {{\n            sni    = \"{TEST_HOST}\"\n            verify = false\n          }}\n        }}\n      }},\n    ]\n  }}\n]\n"
    )
}

/// A process config whose main listener is plain HTTP/1.1 and whose extra
/// ingress file adds the HTTP/2 listener on `h2_port`.
fn process_config(h2_port: u16, upstream_port: u16) -> ProcessConfig {
    ProcessConfig {
        listener_port: free_port(),
        upstream_ports: vec![upstream_port],
        enable_http2: false,
        tls_manual: None,
        admin: None,
        connection_filter_hcl: None,
        rate_limiting_hcl: None,
        server_fragment: None,
        pid_file: None,
        device_files: vec![],
        extra_ingress_files: vec![("h2.hcl".to_string(), h2_ingress_hcl(h2_port, upstream_port))],
        drain_seconds: DRAIN_SECONDS,
        force_timeout_seconds: FORCE_TIMEOUT_SECONDS,
    }
}

/// Reads frames until the second GOAWAY and acknowledges every PING on the
/// way, as a real client does. Returns the last stream id and error code
/// of each GOAWAY.
fn read_graceful_goaways(raw: &mut RawH2) -> Vec<(u32, u32)> {
    let mut goaways = Vec::new();
    while goaways.len() < 2 {
        let Some((kind, flags, _, payload)) = raw.read_frame() else {
            break;
        };
        if kind == FRAME_PING && flags & FLAG_ACK == 0 {
            raw.write_frame(FRAME_PING, FLAG_ACK, 0, &payload);
        }
        if kind == FRAME_GOAWAY {
            goaways.push((
                u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) & ANY_STREAM,
                u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]),
            ));
        }
    }
    goaways
}

fn on_stream(frames: &[RawFrame], stream_id: u32) -> Vec<(u8, u8, Vec<u8>)> {
    frames
        .iter()
        .filter(|f| f.2 == stream_id)
        .map(|f| (f.0, f.1, f.3.clone()))
        .collect()
}

/// On SIGTERM the proxy starts a graceful HTTP/2 shutdown: a GOAWAY that
/// admits every stream and a PING, then, after the PING is acknowledged, a
/// GOAWAY with the last stream it accepted. A stream opened after that is
/// ignored and never reaches the upstream. The in-flight stream completes,
/// and the proxy closes the connection as soon as it does, within the drain
/// period.
#[test]
fn graceful_shutdown_completes_in_flight_streams_and_refuses_new_ones() {
    // Arrange
    let upstream = start_h2_tls_upstream();
    let h2_port = free_port();
    let dir = tempfile::tempdir().expect("the temp dir must be created");
    let cfg = process_config(h2_port, upstream.port());
    let proxy = ProxyProcess::start(&cfg.write_to(dir.path()), cfg.listener_port, PathBuf::new());
    let addr = format!("127.0.0.1:{h2_port}");
    assert!(wait_for_connect(&addr, H2_TIMEOUT));
    let authority = format!("{TEST_HOST}:{h2_port}");
    let mut raw = RawH2::connect(&addr, H2_TIMEOUT);
    raw.send_headers(HELD_STREAM, &raw_get(&authority, "/hold"), true);
    assert!(upstream.wait_until_parked(1, H2_TIMEOUT));
    let head = read_frames_until(&mut raw, |frames| {
        frames
            .iter()
            .any(|f| f.0 == FRAME_HEADERS && f.2 == HELD_STREAM)
    });
    assert!(
        head.iter()
            .any(|f| f.0 == FRAME_HEADERS && f.2 == HELD_STREAM)
    );
    let terminated_at = Instant::now();
    send_signal(proxy.pid, nix::sys::signal::Signal::SIGTERM);
    let goaways = read_graceful_goaways(&mut raw);
    raw.send_headers(LATE_STREAM, &raw_get(&authority, "/"), true);

    // Act
    upstream.release_held();

    // Assert
    assert_eq!(goaways, vec![(ANY_STREAM, 0), (HELD_STREAM, 0)]);
    let frames = read_frames_until(&mut raw, |_| false);
    assert!(raw.peer_closed());
    assert!(terminated_at.elapsed() < Duration::from_secs(DRAIN_SECONDS));
    assert_eq!(
        on_stream(&frames, HELD_STREAM),
        vec![(FRAME_DATA, FLAG_END_STREAM, b"released".to_vec())]
    );
    assert!(on_stream(&frames, LATE_STREAM).is_empty());
    assert_eq!(upstream.streams_accepted(), 1);
}
