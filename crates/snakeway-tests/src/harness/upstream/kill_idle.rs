//! The kill idle upstream: pooled connection faults for reuse tests.

use super::plain::bind_ephemeral;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// An upstream that serves requests normally until the test signals. After
/// the signal, each open connection waits for the bytes of its next request
/// and closes without parsing or answering it.
///
/// The close happens after the proxy wrote the next request to a pooled
/// connection, so the proxy sees the connection close while it reads the
/// response, which is the stale pooled connection case that Pingora retries.
/// A signal applies only to the connections that are open when it is sent,
/// so the connection the proxy opens for the retry serves normally. Every
/// served request line is recorded, so a test can prove each logical request
/// was processed exactly once.
pub struct KillIdleUpstream {
    pub port: u16,
    kill_epoch: Arc<AtomicU64>,
    served: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicU64>,
}

impl KillIdleUpstream {
    /// Signals every open connection to close when its next request
    /// arrives.
    pub fn kill_idle(&self) {
        self.kill_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// The request lines this upstream answered, in the order it answered
    /// them.
    pub fn served_request_lines(&self) -> Vec<String> {
        self.served.lock().unwrap().clone()
    }

    /// The number of connections this upstream accepted.
    pub fn connections(&self) -> u64 {
        self.connections.load(Ordering::SeqCst)
    }
}

pub fn start_kill_idle_upstream() -> KillIdleUpstream {
    let (listener, port) = bind_ephemeral();
    let kill_epoch = Arc::new(AtomicU64::new(0));
    let served = Arc::new(Mutex::new(Vec::new()));
    let connections = Arc::new(AtomicU64::new(0));
    let handle = KillIdleUpstream {
        port,
        kill_epoch: Arc::clone(&kill_epoch),
        served: Arc::clone(&served),
        connections: Arc::clone(&connections),
    };
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            connections.fetch_add(1, Ordering::SeqCst);
            let accepted_epoch = kill_epoch.load(Ordering::SeqCst);
            let kill_epoch = Arc::clone(&kill_epoch);
            let served = Arc::clone(&served);
            thread::spawn(move || {
                let mut stream = stream;
                let mut buf: Vec<u8> = Vec::new();
                let killed = || kill_epoch.load(Ordering::SeqCst) > accepted_epoch;
                while let Some(head_end) = wait_for_head_or_kill(&mut stream, &mut buf, &killed) {
                    let head = buf.drain(..head_end + 4).collect::<Vec<u8>>();
                    let request_line = String::from_utf8_lossy(&head)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    served.lock().unwrap().push(request_line);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    let _ = stream.flush();
                }
            });
        }
    });
    handle
}

/// Reads until one request head is buffered and returns the offset of its
/// terminator. Returns None when the peer closes, or when bytes arrive on a
/// killed connection. The short read timeout makes the kill check run
/// between reads, so the signal is seen before the bytes are parsed.
fn wait_for_head_or_kill(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    killed: &impl Fn() -> bool,
) -> Option<usize> {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
    loop {
        if let Some(end) = find_head_end(buf) {
            return Some(end);
        }
        let mut tmp = [0u8; 4096];
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(_) if killed() => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => return None,
        }
    }
}

/// The offset of the first CRLFCRLF in the buffer, if one arrived.
fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}
