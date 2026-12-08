//! A TLS upstream that offers h2 and http/1.1 through ALPN and records what
//! each connection negotiated.

use super::tls::{generate_upstream_identity, test_upstream_tls_acceptor};
use bytes::Bytes;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// A running ALPN recording upstream.
pub struct AlpnRecordingUpstream {
    port: u16,
    negotiated: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
}

impl AlpnRecordingUpstream {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Blocks until `n` connections have completed the TLS handshake, or the
    /// timeout passes, and returns the ALPN protocol of each connection in
    /// handshake order. None means no protocol was negotiated.
    pub fn wait_for_negotiated(&self, n: usize, timeout: Duration) -> Vec<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        loop {
            let negotiated = self.negotiated.lock().unwrap().clone();
            if negotiated.len() >= n || Instant::now() >= deadline {
                return negotiated;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Starts the upstream. A connection that negotiates h2 gets `ok` on every
/// stream. Any other connection is served as a websocket that echoes every
/// message.
pub fn start_alpn_recording_upstream() -> AlpnRecordingUpstream {
    let (cert_pem, key_pem) = generate_upstream_identity();
    let acceptor = test_upstream_tls_acceptor(&cert_pem, &key_pem, &[b"h2", b"http/1.1"]);
    let (listener, port) = super::plain::bind_ephemeral();
    listener
        .set_nonblocking(true)
        .expect("failed to set nonblocking");
    let negotiated = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&negotiated);

    thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async {
            let listener =
                tokio::net::TcpListener::from_std(listener).expect("failed to adopt listener");
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let recorded = Arc::clone(&recorded);
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let alpn = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
                    let is_h2 = alpn.as_deref() == Some(b"h2".as_slice());
                    recorded.lock().unwrap().push(alpn);
                    if is_h2 {
                        serve_h2(tls).await;
                    } else {
                        echo_websocket(tls).await;
                    }
                });
            }
        });
    });

    AlpnRecordingUpstream { port, negotiated }
}

async fn serve_h2<S>(tls: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Ok(mut connection) = h2::server::handshake(tls).await else {
        return;
    };
    while let Some(Ok((_, mut respond))) = connection.accept().await {
        let response = http::Response::builder().status(200).body(()).unwrap();
        if let Ok(mut send) = respond.send_response(response, false) {
            let _ = send.send_data(Bytes::from_static(b"ok"), true);
        }
    }
}

async fn echo_websocket<S>(tls: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use futures_util::{SinkExt, StreamExt};

    let Ok(mut ws) = tokio_tungstenite::accept_async(tls).await else {
        return;
    };
    while let Some(Ok(message)) = ws.next().await {
        if ws.send(message).await.is_err() {
            break;
        }
    }
}
