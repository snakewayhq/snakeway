use super::{H2_TIMEOUT, get_pseudo_headers};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::configdir::{ManualTls, ProcessConfig, UpstreamTls};
use snakeway_tests::harness::h2_raw::{
    FLAG_ACK, FRAME_DATA, FRAME_GOAWAY, FRAME_HEADERS, FRAME_PING, RawFrame, RawH2, STREAM_ID_MASK,
};
use snakeway_tests::harness::process::{ProxyProcess, send_signal};
use snakeway_tests::harness::server::free_port;
use snakeway_tests::harness::upstream::{H2Upstream, start_h2_tls_upstream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DRAIN_SECONDS: u64 = 4;
const FORCE_TIMEOUT_SECONDS: u64 = 8;
const HELD_STREAM: u32 = 1;
const LATE_STREAM: u32 = 3;

/// A proxy process with an HTTP/2 TLS listener in front of the h2 upstream,
/// and one stream that the upstream holds.
struct HeldStream {
    upstream: H2Upstream,
    proxy: ProxyProcess,
    raw: RawH2,
    authority: String,
    _config_dir: tempfile::TempDir,
}

fn process_config(listener_port: u16, upstream_port: u16) -> ProcessConfig {
    ProcessConfig {
        listener_port,
        upstream_ports: vec![upstream_port],
        upstream_tls: Some(UpstreamTls {
            sni: TEST_HOST.to_string(),
        }),
        route_path: "/".to_string(),
        enable_http2: true,
        tls_manual: Some(ManualTls::default()),
        admin: None,
        connection_filter_hcl: None,
        rate_limiting_hcl: None,
        server_fragment: None,
        pid_file: None,
        device_files: vec![],
        extra_ingress_files: vec![],
        drain_seconds: DRAIN_SECONDS,
        force_timeout_seconds: FORCE_TIMEOUT_SECONDS,
    }
}

/// Starts the proxy process, opens a stream that the upstream holds, and
/// reads its response head.
fn hold_a_stream() -> HeldStream {
    let upstream = start_h2_tls_upstream();
    let listener_port = free_port();
    let config_dir = tempfile::tempdir().expect("the temp dir must be created");
    let cfg = process_config(listener_port, upstream.port());
    let proxy = ProxyProcess::start(
        &cfg.write_to(config_dir.path()),
        listener_port,
        PathBuf::new(),
    );
    let authority = format!("{TEST_HOST}:{listener_port}");
    let mut raw = RawH2::connect(&format!("127.0.0.1:{listener_port}"), H2_TIMEOUT);
    raw.send_headers(HELD_STREAM, &get_pseudo_headers(&authority, "/hold"), true);
    assert_eq!(upstream.wait_for_streams_parked(1, H2_TIMEOUT), 1);
    raw.read_frames_until(|frames| {
        frames
            .iter()
            .any(|f| f.kind == FRAME_HEADERS && f.stream_id == HELD_STREAM)
    });
    HeldStream {
        upstream,
        proxy,
        raw,
        authority,
        _config_dir: config_dir,
    }
}

fn terminate(proxy: &ProxyProcess) {
    send_signal(proxy.pid, nix::sys::signal::Signal::SIGTERM);
}

/// Reads frames until a GOAWAY that names the last accepted stream, and
/// acknowledges every PING on the way, as a real client does. Returns every
/// GOAWAY as its last stream id and error code.
fn read_until_final_goaway(raw: &mut RawH2) -> Vec<(u32, h2::Reason)> {
    let mut goaways = Vec::new();
    while let Some(frame) = raw.read_frame() {
        if frame.kind == FRAME_PING && !frame.has_flag(FLAG_ACK) {
            raw.write_frame(FRAME_PING, FLAG_ACK, 0, &frame.payload);
        }
        if frame.kind == FRAME_GOAWAY {
            let goaway = frame.goaway_fields();
            goaways.push(goaway);
            if goaway.0 != STREAM_ID_MASK {
                break;
            }
        }
    }
    goaways
}

fn frames_on_stream(frames: &[RawFrame], stream_id: u32) -> Vec<(u8, Vec<u8>)> {
    frames
        .iter()
        .filter(|f| f.stream_id == stream_id)
        .map(|f| (f.kind, f.payload.clone()))
        .collect()
}

/// On SIGTERM the proxy starts a graceful HTTP/2 shutdown and sends a GOAWAY
/// with NO_ERROR that names the in-flight stream as the last one it
/// accepted. Nothing panics. This pins Pingora behavior through Snakeway
/// config.
#[test]
fn graceful_shutdown_names_the_last_accepted_stream() {
    // Arrange
    let mut held = hold_a_stream();

    // Act
    terminate(&held.proxy);

    // Assert
    let goaways = read_until_final_goaway(&mut held.raw);
    assert_eq!(goaways.last(), Some(&(HELD_STREAM, h2::Reason::NO_ERROR)));
    assert!(
        goaways
            .iter()
            .all(|(_, reason)| *reason == h2::Reason::NO_ERROR)
    );
    assert!(!held.proxy.panicked());
}

/// After the final GOAWAY, the in-flight stream completes when the upstream
/// releases it, and the proxy closes the connection as soon as it does,
/// before the drain period ends. A stream opened after the final GOAWAY is
/// ignored: it gets no frame and never reaches the upstream. Nothing panics.
/// This pins Pingora behavior through Snakeway config.
#[test]
fn graceful_shutdown_completes_the_in_flight_stream_and_ignores_new_ones() {
    // Arrange
    let mut held = hold_a_stream();
    let terminated_at = Instant::now();
    terminate(&held.proxy);
    read_until_final_goaway(&mut held.raw);
    held.raw
        .send_headers(LATE_STREAM, &get_pseudo_headers(&held.authority, "/"), true);

    // Act
    held.upstream.release_held();

    // Assert
    let frames = held.raw.read_frames_until(|_| false);
    assert!(held.raw.peer_closed());
    assert!(terminated_at.elapsed() < Duration::from_secs(DRAIN_SECONDS));
    assert_eq!(
        frames_on_stream(&frames, HELD_STREAM),
        vec![(FRAME_DATA, b"released".to_vec())]
    );
    assert!(frames.iter().any(|f| f.ends_data_on(HELD_STREAM)));
    assert!(frames_on_stream(&frames, LATE_STREAM).is_empty());
    assert_eq!(held.upstream.streams_accepted(), 1);
    assert!(!held.proxy.panicked());
}
