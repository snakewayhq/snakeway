//! The capture upstream: records the raw bytes of a chunked request.

use super::super::plain::{bind_ephemeral, find_head_end};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// An upstream that reads one chunked request per connection through the
/// end of its trailer section, records the raw bytes, and answers 200. A test
/// reads the bytes to see the exact chunk framing and trailer fields the
/// proxy forwarded.
pub struct CaptureUpstream {
    pub port: u16,
    captured: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl CaptureUpstream {
    /// The raw bytes of each request this upstream read, in arrival order.
    pub fn captured(&self) -> Vec<Vec<u8>> {
        self.captured.lock().unwrap().clone()
    }

    /// Waits until this upstream recorded at least `count` requests, then
    /// returns the raw bytes of each. A request is recorded only when its
    /// connection ends, which can be after the client already read the
    /// proxy's response. Panics when `timeout` passes first.
    pub fn wait_for_captured(&self, count: usize, timeout: Duration) -> Vec<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        loop {
            let captured = self.captured();
            if captured.len() >= count {
                return captured;
            }
            assert!(
                Instant::now() < deadline,
                "the capture upstream recorded {} of {count} requests",
                captured.len()
            );
            thread::sleep(CAPTURE_POLL_INTERVAL);
        }
    }
}

pub fn start_chunked_capture_upstream() -> CaptureUpstream {
    let (listener, port) = bind_ephemeral();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_for_thread = Arc::clone(&captured);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let captured = Arc::clone(&captured_for_thread);
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                while !ends_chunked_message(&buf) {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                captured.lock().unwrap().push(buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            });
        }
    });
    CaptureUpstream { port, captured }
}

/// Whether the buffer holds a request head and a chunked body through the
/// empty line that ends the trailer section. Chunk sizes are parsed, so
/// chunk data that happens to look like a last chunk does not end the read.
/// A size line that does not parse also ends the read, because no more bytes
/// can make the body valid.
fn ends_chunked_message(buf: &[u8]) -> bool {
    let Some(head_end) = find_head_end(buf) else {
        return false;
    };
    let mut pos = head_end + 4;
    loop {
        let Some(line_len) = find(&buf[pos..], b"\r\n") else {
            return false;
        };
        let line = String::from_utf8_lossy(&buf[pos..pos + line_len]);
        let size_text = line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            return true;
        };
        pos += line_len + 2;
        if size == 0 {
            let trailers = &buf[pos..];
            return trailers.starts_with(b"\r\n") || find(trailers, b"\r\n\r\n").is_some();
        }
        pos = pos.saturating_add(size).saturating_add(2);
        if pos > buf.len() {
            return false;
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
