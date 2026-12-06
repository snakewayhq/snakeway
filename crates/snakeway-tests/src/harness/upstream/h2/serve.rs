//! Per connection and per stream behavior of the h2 upstream.

use super::{LARGE_RESPONSE_BYTES, State};
use bytes::Bytes;
use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The DATA chunk size of the `/large` path, the default maximum frame size.
const LARGE_CHUNK: usize = 16 * 1024;

/// How the upstream ended a stream it answered.
enum StreamEnd {
    Completed,
    Reset,
    Failed,
}

impl From<Result<(), h2::Error>> for StreamEnd {
    fn from(result: Result<(), h2::Error>) -> Self {
        match result {
            Ok(()) => Self::Completed,
            Err(e) if e.is_reset() => Self::Reset,
            Err(_) => Self::Failed,
        }
    }
}

pub(super) async fn serve_connection<S>(tls: S, state: Arc<State>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Ok(mut connection) = h2::server::handshake(tls).await else {
        return;
    };

    while let Some(request) = connection.accept().await {
        let Ok((request, respond)) = request else {
            break;
        };
        state.streams_accepted.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(serve_stream(request, respond, Arc::clone(&state)));
    }
}

async fn serve_stream(
    request: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    state: Arc<State>,
) {
    let path = request.uri().path().to_string();
    let pseudo = pseudo_header_lines(&request);
    let headers = request.headers().clone();
    let mut recv = request.into_body();
    let received = read_body(&mut recv).await;
    state
        .body_bytes
        .fetch_add(received.len() as u64, Ordering::SeqCst);

    if path == "/refuse" {
        state.streams_refused.fetch_add(1, Ordering::SeqCst);
        respond.send_reset(h2::Reason::REFUSED_STREAM);
        return;
    }

    if path == "/fail" {
        respond.send_reset(h2::Reason::INTERNAL_ERROR);
        return;
    }

    let response = http::Response::builder()
        .status(200)
        .header("x-upstream", "h2")
        .body(())
        .unwrap();
    let Ok(mut send) = respond.send_response(response, false) else {
        state.streams_reset.fetch_add(1, Ordering::SeqCst);
        return;
    };

    let end = match path.as_str() {
        "/echo" => {
            let mut echo = pseudo.into_bytes();
            for (name, value) in &headers {
                if let Ok(value) = value.to_str() {
                    echo.extend_from_slice(format!("{name}: {value}\n").as_bytes());
                }
            }
            StreamEnd::from(send.send_data(Bytes::from(echo), true))
        }
        "/trailers" => {
            let mut trailers = http::HeaderMap::new();
            trailers.insert("x-summary", "done".parse().unwrap());
            StreamEnd::from(
                send.send_data(Bytes::from_static(b"payload"), false)
                    .and_then(|()| send.send_trailers(trailers)),
            )
        }
        "/hold" => hold_stream(&mut send, &state).await,
        "/large" => send_large(&mut send, &state).await,
        _ => StreamEnd::from(send.send_data(Bytes::from_static(b"ok"), true)),
    };

    match end {
        StreamEnd::Completed => {
            state.streams_completed.fetch_add(1, Ordering::SeqCst);
        }
        StreamEnd::Reset => {
            state.streams_reset.fetch_add(1, Ordering::SeqCst);
        }
        StreamEnd::Failed => {}
    }
    state
        .stream_body_bytes
        .lock()
        .unwrap()
        .push(received.len() as u64);
}

/// Parks the stream until the release signal fires or the peer resets the
/// stream. The watch value carries the permit, so a release before the park
/// is still seen.
async fn hold_stream(send: &mut h2::SendStream<Bytes>, state: &State) -> StreamEnd {
    let mut released_rx = state.release_tx.subscribe();
    state.parked_tx.send_modify(|count| *count += 1);
    let end = tokio::select! {
        released = released_rx.wait_for(|released| *released) => match released {
            Ok(_) => None,
            Err(_) => Some(StreamEnd::Failed),
        },
        _ = poll_fn(|cx| send.poll_reset(cx)) => Some(StreamEnd::Reset),
    };
    state.parked_tx.send_modify(|count| *count -= 1);
    match end {
        Some(end) => end,
        None => StreamEnd::from(send.send_data(Bytes::from_static(b"released"), true)),
    }
}

/// Sends [`LARGE_RESPONSE_BYTES`] one chunk at a time, each only after flow
/// control grants capacity for it, and counts every byte handed over.
async fn send_large(send: &mut h2::SendStream<Bytes>, state: &State) -> StreamEnd {
    let chunk = Bytes::from(vec![b'x'; LARGE_CHUNK]);
    let mut remaining = LARGE_RESPONSE_BYTES as usize;
    while remaining > 0 {
        let wanted = remaining.min(LARGE_CHUNK);
        send.reserve_capacity(wanted);
        let granted = match poll_fn(|cx| send.poll_capacity(cx)).await {
            Some(Ok(0)) => continue,
            Some(Ok(granted)) => granted.min(wanted),
            Some(Err(e)) => return StreamEnd::from(Err(e)),
            None => return StreamEnd::Failed,
        };
        if let Err(e) = send.send_data(chunk.slice(..granted), granted == remaining) {
            return StreamEnd::from(Err(e));
        }
        state
            .response_bytes_sent
            .fetch_add(granted as u64, Ordering::SeqCst);
        remaining -= granted;
    }
    StreamEnd::Completed
}

/// The request pseudo-headers as `name: value` lines, in the order the
/// echo body lists them.
fn pseudo_header_lines<B>(request: &http::Request<B>) -> String {
    let uri = request.uri();
    format!(
        ":method: {}\n:scheme: {}\n:authority: {}\n:path: {}\n",
        request.method(),
        uri.scheme_str().unwrap_or_default(),
        uri.authority().map(|a| a.as_str()).unwrap_or_default(),
        uri.path_and_query().map(|p| p.as_str()).unwrap_or_default(),
    )
}

async fn read_body(recv: &mut h2::RecvStream) -> Vec<u8> {
    let mut body = Vec::new();
    while let Some(chunk) = recv.data().await {
        match chunk {
            Ok(data) => {
                let _ = recv.flow_control().release_capacity(data.len());
                body.extend_from_slice(&data);
            }
            Err(_) => break,
        }
    }
    body
}
