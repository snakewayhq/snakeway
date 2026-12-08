//! An HTTP/2 over TLS upstream on the h2 crate server side.
//!
//! Behavior is selected per request path:
//! `/echo` mirrors the request pseudo-headers and headers into the response
//! body, one `name: value` line each,
//! `/trailers` responds with a body and trailer fields,
//! `/fail` resets the stream without a response,
//! `/refuse` refuses the stream with `REFUSED_STREAM`, which a client may retry,
//! `/hold` parks the stream until released,
//! `/large` sends [`LARGE_RESPONSE_BYTES`] as flow control allows,
//! and every other path answers `ok`.
//! Every 200 response carries an `x-upstream: h2` header.
//!
//! The upstream counts streams by how they end and records the request body
//! byte count of each stream, so tests measure what the proxy actually sent
//! and cancelled.

mod serve;

use super::tls::{generate_upstream_identity, test_upstream_tls_acceptor};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tokio::net::TcpListener as AsyncTcpListener;
use tokio::sync::watch;

/// The response body size of the `/large` path.
pub const LARGE_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

/// A count that tests can wait on without polling.
struct Counter(watch::Sender<u64>);

impl Counter {
    fn new() -> Self {
        Self(watch::channel(0).0)
    }

    fn add(&self, n: u64) {
        self.0.send_modify(|count| *count += n);
    }

    fn get(&self) -> u64 {
        *self.0.borrow()
    }
}

/// State shared by every connection and stream of one upstream.
struct UpstreamState {
    request_body_bytes: Counter,
    stream_body_bytes: Mutex<Vec<u64>>,
    streams_accepted: Counter,
    streams_completed: Counter,
    streams_reset: Counter,
    streams_failed: Counter,
    streams_refused: Counter,
    reset_reasons: Mutex<Vec<h2::Reason>>,
    large_response_bytes_sent: Counter,
    /// Release signal for parked `/hold` streams. A release before a stream
    /// parks is still seen, because the watch value stays set.
    release_tx: watch::Sender<bool>,
    streams_parked: Counter,
}

/// A running h2 over TLS upstream. Dropping it stops the listener and every
/// connection.
pub struct H2Upstream {
    port: u16,
    state: Arc<UpstreamState>,
    rt: Arc<tokio::runtime::Runtime>,
    shutdown_tx: watch::Sender<bool>,
}

impl H2Upstream {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Total request body bytes received across all streams.
    pub fn total_request_body_bytes(&self) -> u64 {
        self.state.request_body_bytes.get()
    }

    /// Request body byte counts, one entry per accepted stream, in the order
    /// the bodies ended. Each entry is recorded before the stream answers.
    pub fn stream_body_bytes(&self) -> Vec<u64> {
        self.state.stream_body_bytes.lock().unwrap().clone()
    }

    /// How many streams the upstream accepted, counted when the request
    /// head arrives and before the body is read.
    pub fn streams_accepted(&self) -> u64 {
        self.state.streams_accepted.get()
    }

    /// How many streams the upstream answered in full.
    pub fn streams_completed(&self) -> u64 {
        self.state.streams_completed.get()
    }

    /// How many streams the peer reset while the upstream answered them.
    pub fn streams_reset(&self) -> u64 {
        self.state.streams_reset.get()
    }

    /// How many streams ended on an error that was not a stream reset, such
    /// as a lost connection.
    pub fn streams_failed(&self) -> u64 {
        self.state.streams_failed.get()
    }

    /// How many streams the upstream refused on the `/refuse` path.
    pub fn streams_refused(&self) -> u64 {
        self.state.streams_refused.get()
    }

    /// The error codes of the stream resets the upstream received, in order.
    pub fn reset_reasons(&self) -> Vec<h2::Reason> {
        self.state.reset_reasons.lock().unwrap().clone()
    }

    /// Response body bytes the `/large` path has handed to the h2 send
    /// stream, which flow control bounds.
    pub fn large_response_bytes_sent(&self) -> u64 {
        self.state.large_response_bytes_sent.get()
    }

    /// Blocks until the upstream has accepted `n` streams, or the timeout
    /// passes. Returns the count it saw last.
    pub fn wait_for_streams_accepted(&self, n: u64, timeout: Duration) -> u64 {
        self.wait_for(&self.state.streams_accepted, n, timeout)
    }

    /// Blocks until the upstream has completed `n` streams, or the timeout
    /// passes. Returns the count it saw last.
    pub fn wait_for_streams_completed(&self, n: u64, timeout: Duration) -> u64 {
        self.wait_for(&self.state.streams_completed, n, timeout)
    }

    /// Blocks until the upstream has received `n` stream resets, or the
    /// timeout passes. Returns the count it saw last.
    pub fn wait_for_streams_reset(&self, n: u64, timeout: Duration) -> u64 {
        self.wait_for(&self.state.streams_reset, n, timeout)
    }

    /// Blocks until `n` streams are parked on the `/hold` path, or the
    /// timeout passes. Returns the count it saw last.
    pub fn wait_for_streams_parked(&self, n: u64, timeout: Duration) -> u64 {
        self.wait_for(&self.state.streams_parked, n, timeout)
    }

    /// Blocks until the `/large` send count reaches `at_least` and then stays
    /// the same for `quiet`, or the timeout passes. Returns the count it saw
    /// last. No event marks a stall, so this is a heuristic: the count must
    /// hold still for the quiet window.
    pub fn wait_for_large_send_stall(
        &self,
        at_least: u64,
        quiet: Duration,
        timeout: Duration,
    ) -> u64 {
        let mut sent_rx = self.state.large_response_bytes_sent.0.subscribe();
        self.rt.block_on(async {
            let stalled = async {
                if sent_rx.wait_for(|sent| *sent >= at_least).await.is_ok() {
                    while tokio::time::timeout(quiet, sent_rx.changed()).await.is_ok() {}
                }
            };
            let _ = tokio::time::timeout(timeout, stalled).await;
        });
        self.large_response_bytes_sent()
    }

    /// Releases streams parked by the `/hold` path, present and future.
    /// `send_replace` sets the value even with no receivers, so a release
    /// before any stream parked is still seen later.
    pub fn release_held(&self) {
        self.state.release_tx.send_replace(true);
    }

    fn wait_for(&self, counter: &Counter, n: u64, timeout: Duration) -> u64 {
        let mut count_rx = counter.0.subscribe();
        self.rt.block_on(async {
            let _ = tokio::time::timeout(timeout, count_rx.wait_for(|count| *count >= n)).await;
        });
        counter.get()
    }
}

impl Drop for H2Upstream {
    fn drop(&mut self) {
        self.shutdown_tx.send_replace(true);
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
    let state = Arc::new(UpstreamState {
        request_body_bytes: Counter::new(),
        stream_body_bytes: Mutex::new(Vec::new()),
        streams_accepted: Counter::new(),
        streams_completed: Counter::new(),
        streams_reset: Counter::new(),
        streams_failed: Counter::new(),
        streams_refused: Counter::new(),
        reset_reasons: Mutex::new(Vec::new()),
        large_response_bytes_sent: Counter::new(),
        release_tx: watch::channel(false).0,
        streams_parked: Counter::new(),
    });
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    let accept_state = Arc::clone(&state);
    let accept_rt = Arc::clone(&rt);
    thread::spawn(move || {
        accept_rt.block_on(async {
            let listener =
                AsyncTcpListener::from_std(listener).expect("failed to adopt h2 listener");
            loop {
                let accepted = tokio::select! {
                    accepted = listener.accept() => accepted,
                    _ = shutdown_rx.wait_for(|stop| *stop) => return,
                };
                let Ok((tcp, _)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(10)).await;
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

    H2Upstream {
        port,
        state,
        rt,
        shutdown_tx,
    }
}
