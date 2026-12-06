//! An HTTP/2 over TLS upstream on the h2 crate server side.
//!
//! Behavior is selected per request path:
//! `/echo` mirrors the request pseudo-headers and headers into the response
//! body, one `name: value` line each, and answers with an `x-upstream: h2`
//! header,
//! `/trailers` responds with a body and trailer fields,
//! `/fail` resets the stream without a response,
//! `/refuse` refuses the stream with `REFUSED_STREAM`, which a client may retry,
//! `/hold` parks the stream until released,
//! `/large` sends [`LARGE_RESPONSE_BYTES`] as flow control allows.
//!
//! Every stream records its request body byte count and observed resets, so
//! tests measure what the proxy actually sent and cancelled.

mod serve;

use super::tls::{generate_upstream_identity, test_upstream_tls_acceptor};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::net::TcpListener as AsyncTcpListener;
use tokio::sync::watch;

/// The response body size of the `/large` path.
pub const LARGE_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

/// State shared by every connection and stream of one upstream.
struct State {
    body_bytes: AtomicU64,
    stream_body_bytes: Mutex<Vec<u64>>,
    streams_accepted: AtomicU64,
    streams_completed: AtomicU64,
    streams_reset: AtomicU64,
    streams_refused: AtomicU64,
    response_bytes_sent: AtomicU64,
    /// Release signal for parked `/hold` streams. A release before a stream
    /// parks is still seen, because the watch value stays set.
    release_tx: watch::Sender<bool>,
    parked_tx: watch::Sender<u64>,
}

/// A running h2 over TLS upstream.
pub struct H2Upstream {
    port: u16,
    state: Arc<State>,
    rt: Arc<tokio::runtime::Runtime>,
}

impl H2Upstream {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Total request body bytes received across all streams.
    pub fn total_request_body_bytes(&self) -> u64 {
        self.state.body_bytes.load(Ordering::SeqCst)
    }

    /// Request body byte counts, one entry per stream, in completion order.
    pub fn stream_body_bytes(&self) -> Vec<u64> {
        self.state.stream_body_bytes.lock().unwrap().clone()
    }

    /// How many client streams the upstream observed as reset.
    pub fn streams_reset(&self) -> u64 {
        self.state.streams_reset.load(Ordering::SeqCst)
    }

    /// How many streams the upstream answered.
    pub fn streams_completed(&self) -> u64 {
        self.state.streams_completed.load(Ordering::SeqCst)
    }

    /// How many streams the upstream refused on the `/refuse` path.
    pub fn streams_refused(&self) -> u64 {
        self.state.streams_refused.load(Ordering::SeqCst)
    }

    /// How many streams the upstream accepted, counted when the request
    /// head arrives and before the body is read.
    pub fn streams_accepted(&self) -> u64 {
        self.state.streams_accepted.load(Ordering::SeqCst)
    }

    /// Response body bytes the `/large` path has handed to the h2 send
    /// stream, which flow control bounds.
    pub fn response_bytes_sent(&self) -> u64 {
        self.state.response_bytes_sent.load(Ordering::SeqCst)
    }

    /// Blocks until the upstream has accepted `n` streams, or the timeout
    /// passes. Returns the count it saw last.
    pub fn wait_for_streams_accepted(&self, n: u64, timeout: Duration) -> u64 {
        wait_for_count(&self.state.streams_accepted, n, timeout)
    }

    /// Blocks until the upstream has completed `n` streams, or the timeout
    /// passes. Returns the count it saw last.
    pub fn wait_for_streams_completed(&self, n: u64, timeout: Duration) -> u64 {
        wait_for_count(&self.state.streams_completed, n, timeout)
    }

    /// Blocks until the upstream has observed `n` reset streams, or the
    /// timeout passes. Returns the count it saw last.
    pub fn wait_for_streams_reset(&self, n: u64, timeout: Duration) -> u64 {
        wait_for_count(&self.state.streams_reset, n, timeout)
    }

    /// Blocks until the `/large` send count reaches `at_least` and then
    /// stays the same for `quiet`, or the timeout passes. Returns the count
    /// it saw last.
    pub fn wait_for_send_stall(&self, at_least: u64, quiet: Duration, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let mut last = self.response_bytes_sent();
        let mut unchanged_since = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(10));
            let now = self.response_bytes_sent();
            if now != last {
                last = now;
                unchanged_since = Instant::now();
            } else if last >= at_least && unchanged_since.elapsed() >= quiet {
                return last;
            }
            if Instant::now() >= deadline {
                return last;
            }
        }
    }

    /// Releases streams parked by the `/hold` path, present and future.
    /// `send_replace` sets the value even with no receivers, so a release
    /// before any stream parked is still seen later.
    pub fn release_held(&self) {
        self.state.release_tx.send_replace(true);
    }

    /// Blocks until `n` streams are parked on the `/hold` path, or the
    /// timeout passes. Returns false on timeout. A test asserting a stall
    /// waits here before it measures anything.
    pub fn wait_until_parked(&self, n: u64, timeout: Duration) -> bool {
        let mut parked_rx = self.state.parked_tx.subscribe();
        self.rt.block_on(async {
            tokio::time::timeout(timeout, async {
                loop {
                    if *parked_rx.borrow() >= n {
                        return true;
                    }
                    let changed = parked_rx.changed().await;
                    if changed.is_err() {
                        return false;
                    }
                }
            })
            .await
            .unwrap_or(false)
        })
    }
}

/// Starts an h2 over TLS upstream presenting a fresh self-signed certificate.
pub fn start_h2_tls_upstream() -> H2Upstream {
    let (cert_pem, key_pem) = generate_upstream_identity();
    let acceptor = Arc::new(test_upstream_tls_acceptor(&cert_pem, &key_pem, &[b"h2"]));
    let (listener, port) = super::plain::bind_ephemeral();
    listener
        .set_nonblocking(true)
        .expect("failed to set nonblocking");

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime"),
    );
    let state = Arc::new(State {
        body_bytes: AtomicU64::new(0),
        stream_body_bytes: Mutex::new(Vec::new()),
        streams_accepted: AtomicU64::new(0),
        streams_completed: AtomicU64::new(0),
        streams_reset: AtomicU64::new(0),
        streams_refused: AtomicU64::new(0),
        response_bytes_sent: AtomicU64::new(0),
        release_tx: watch::channel(false).0,
        parked_tx: watch::channel(0u64).0,
    });

    let accept_state = Arc::clone(&state);
    let accept_rt = Arc::clone(&rt);
    thread::spawn(move || {
        accept_rt.block_on(async {
            let listener =
                AsyncTcpListener::from_std(listener).expect("failed to adopt h2 listener");
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    continue;
                };
                let acceptor = Arc::clone(&acceptor);
                let state = Arc::clone(&accept_state);
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    serve::serve_connection(tls, state).await;
                });
            }
        });
    });

    H2Upstream { port, state, rt }
}

fn wait_for_count(counter: &AtomicU64, n: u64, timeout: Duration) -> u64 {
    let deadline = Instant::now() + timeout;
    loop {
        let count = counter.load(Ordering::SeqCst);
        if count >= n || Instant::now() >= deadline {
            return count;
        }
        thread::sleep(Duration::from_millis(10));
    }
}
