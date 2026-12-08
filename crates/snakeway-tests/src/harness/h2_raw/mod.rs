//! A raw HTTP/2 frame writer for protocol abuse tests.
//!
//! The writer connects over TLS with the h2 ALPN identifier and then ignores
//! the protocol: it never applies or acknowledges the server's SETTINGS, it
//! writes frames the spec forbids, and it reads whatever the server answers.
//! Every frame the builder produces is byte exact, so tests know what left
//! the machine.

use crate::constants::TEST_HOST;
use crate::h2_over_tls::NoCertVerify;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod frame;

pub use frame::*;

/// A raw h2 connection. Reads and writes are synchronous, and every read
/// ends by the exchange deadline that `connect` sets.
pub struct RawH2 {
    stream: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    deadline: Instant,
    peer_closed: bool,
}

impl RawH2 {
    /// Connects over TLS with ALPN h2 and sends the connection preface and an
    /// empty SETTINGS frame. `timeout` bounds the whole exchange, so every
    /// read ends by then. Use [`RawH2::connect_with_bad_preface`] for the
    /// preface abuse variant.
    pub fn connect(addr: &str, timeout: Duration) -> Self {
        let mut raw = Self::tls_only(addr, timeout);
        raw.write_all_raw(CONNECTION_PREFACE);
        raw.write_frame(FRAME_SETTINGS, 0, 0, &[]);
        raw
    }

    /// Connects over TLS and writes junk where the preface belongs.
    pub fn connect_with_bad_preface(addr: &str, timeout: Duration) -> Self {
        let mut raw = Self::tls_only(addr, timeout);
        raw.write_all_raw(b"THIS IS NOT A PREFACE\r\n\r\n");
        raw
    }

    fn tls_only(addr: &str, timeout: Duration) -> Self {
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertVerify))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];

        let connector = rustls::ClientConnection::new(Arc::new(config), server_name())
            .expect("client connection");
        let tcp = TcpStream::connect(addr).expect("tcp connect");
        tcp.set_read_timeout(Some(timeout)).expect("read timeout");
        tcp.set_write_timeout(Some(timeout)).expect("write timeout");
        tcp.set_nodelay(true).expect("nodelay");
        let stream = rustls::StreamOwned::new(connector, tcp);
        Self {
            stream,
            deadline: Instant::now() + timeout,
            peer_closed: false,
        }
    }

    /// Writes one frame with a 24 bit length, type, flags, and stream id.
    pub fn write_frame(&mut self, frame_type: u8, flags: u8, stream_id: u32, payload: &[u8]) {
        let mut frame = Vec::with_capacity(9 + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..4]);
        frame.push(frame_type);
        frame.push(flags);
        frame.extend_from_slice(&stream_id.to_be_bytes());
        frame.extend_from_slice(payload);
        self.write_all_raw(&frame);
    }

    /// Sends a SETTINGS frame with id and value pairs.
    pub fn send_settings(&mut self, settings: &[(u16, u32)]) {
        let mut payload = Vec::with_capacity(settings.len() * 6);
        for (id, value) in settings {
            payload.extend_from_slice(&id.to_be_bytes());
            payload.extend_from_slice(&value.to_be_bytes());
        }
        self.write_frame(FRAME_SETTINGS, 0, 0, &payload);
    }

    /// Sends a HEADERS frame whose header block is HPACK literals without
    /// indexing and without Huffman coding, one `[name, value]` pair per
    /// header.
    pub fn send_headers(&mut self, stream_id: u32, headers: &[(&str, &str)], end_stream: bool) {
        let mut block = Vec::new();
        for (name, value) in headers {
            block.push(0x00);
            write_hpack_string(&mut block, name.as_bytes());
            write_hpack_string(&mut block, value.as_bytes());
        }
        let flags = if end_stream {
            FLAG_END_STREAM | FLAG_END_HEADERS
        } else {
            FLAG_END_HEADERS
        };
        self.write_frame(FRAME_HEADERS, flags, stream_id, &block);
    }

    /// Sends a DATA frame on a stream.
    pub fn send_data(&mut self, stream_id: u32, data: &[u8], end_stream: bool) {
        let flags = if end_stream { FLAG_END_STREAM } else { 0 };
        self.write_frame(FRAME_DATA, flags, stream_id, data);
    }

    /// Sends RST_STREAM with an error code.
    pub fn send_rst_stream(&mut self, stream_id: u32, error_code: u32) {
        self.write_frame(FRAME_RST_STREAM, 0, stream_id, &error_code.to_be_bytes());
    }

    /// Sends a GOAWAY frame with the last stream id and an error code.
    pub fn send_goaway(&mut self, last_stream_id: u32, error_code: u32) {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&last_stream_id.to_be_bytes());
        payload.extend_from_slice(&error_code.to_be_bytes());
        self.write_frame(FRAME_GOAWAY, 0, 0, &payload);
    }

    /// Sends `count` empty SETTINGS frames without reading anything between
    /// them.
    pub fn flood_settings(&mut self, count: usize) {
        for _ in 0..count {
            self.write_frame(FRAME_SETTINGS, 0, 0, &[]);
        }
    }

    /// Sends a WINDOW_UPDATE with the increment on a stream.
    pub fn send_window_update(&mut self, stream_id: u32, increment: u32) {
        self.write_frame(FRAME_WINDOW_UPDATE, 0, stream_id, &increment.to_be_bytes());
    }

    /// Reads one frame. None when the peer closes or the exchange deadline
    /// passes first. TLS handshake bytes are drained transparently.
    pub fn read_frame(&mut self) -> Option<RawFrame> {
        let mut header = [0u8; 9];
        self.read_all_raw(&mut header)?;
        let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
        let mut payload = vec![0u8; length];
        if length > 0 {
            self.read_all_raw(&mut payload)?;
        }
        Some(RawFrame {
            kind: header[3],
            flags: header[4],
            stream_id: u32::from_be_bytes([header[5], header[6], header[7], header[8]])
                & STREAM_ID_MASK,
            payload,
        })
    }

    /// Reads frames until `done` accepts the frames read so far, the peer
    /// closes, or the exchange deadline passes. Returns every frame read.
    pub fn read_frames_until(&mut self, done: impl Fn(&[RawFrame]) -> bool) -> Vec<RawFrame> {
        let mut frames = Vec::new();
        while !done(&frames) {
            let Some(frame) = self.read_frame() else {
                break;
            };
            frames.push(frame);
        }
        frames
    }

    /// Reads frames until the server resets a stream, sends GOAWAY, closes
    /// the connection, or the exchange deadline passes.
    pub fn read_until_server_ends(&mut self) -> ServerEnding {
        while let Some(frame) = self.read_frame() {
            match frame.kind {
                FRAME_RST_STREAM => {
                    return ServerEnding::StreamReset {
                        stream_id: frame.stream_id,
                        reason: frame.reset_reason(),
                    };
                }
                FRAME_GOAWAY => {
                    let (last_stream_id, reason) = frame.goaway_fields();
                    return ServerEnding::GoAway {
                        last_stream_id,
                        reason,
                    };
                }
                _ => {}
            }
        }
        if self.peer_closed {
            ServerEnding::Closed
        } else {
            ServerEnding::TimedOut
        }
    }

    /// True when the last failed read ended because the peer closed the
    /// connection or reset it, and false when it ended on the read timeout.
    pub fn peer_closed(&self) -> bool {
        self.peer_closed
    }

    fn write_all_raw(&mut self, bytes: &[u8]) {
        let mut cursor = 0;
        while cursor < bytes.len() {
            match self.stream.write(&bytes[cursor..]) {
                Ok(0) => panic!("peer closed during write"),
                Ok(n) => cursor += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => panic!("write failed: {e}"),
            }
        }
        self.stream.flush().expect("flush failed");
    }

    fn read_all_raw(&mut self, buf: &mut [u8]) -> Option<()> {
        let mut cursor = 0;
        while cursor < buf.len() {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            self.stream
                .sock
                .set_read_timeout(Some(remaining))
                .expect("read timeout");
            match self.stream.read(&mut buf[cursor..]) {
                Ok(0) => {
                    self.peer_closed = true;
                    return None;
                }
                Ok(n) => cursor += n,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return None;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.peer_closed = true;
                    return None;
                }
            }
        }
        Some(())
    }
}

fn server_name() -> ServerName<'static> {
    ServerName::try_from(TEST_HOST).expect("valid server name")
}

/// Writes an HPACK string literal: no Huffman coding, one varint length.
fn write_hpack_string(out: &mut Vec<u8>, value: &[u8]) {
    write_varint(out, value.len(), 7);
    out.extend_from_slice(value);
}

fn write_varint(out: &mut Vec<u8>, value: usize, prefix_bits: u32) {
    let max = (1usize << prefix_bits) - 1;
    if value < max {
        out.push(value as u8);
        return;
    }
    out.push(max as u8);
    let mut rest = value - max;
    while rest >= 128 {
        out.push((rest % 128 + 128) as u8);
        rest /= 128;
    }
    out.push(rest as u8);
}
