//! Per connection and per stream behavior of the h2 upstream.

use super::{LARGE_RESPONSE_BYTES, UpstreamState};
use bytes::Bytes;
use std::future::poll_fn;
use std::sync::Arc;

/// The DATA chunk size of the `/large` path, the default maximum frame size.
const LARGE_CHUNK_BYTES: usize = 16 * 1024;

/// The behavior a request path selects.
enum Route {
    Echo,
    Trailers,
    Fail,
    Refuse,
    Hold,
    Large,
    Ok,
}

impl Route {
    fn from_path(path: &str) -> Self {
        match path {
            "/echo" => Self::Echo,
            "/trailers" => Self::Trailers,
            "/fail" => Self::Fail,
            "/refuse" => Self::Refuse,
            "/hold" => Self::Hold,
            "/large" => Self::Large,
            _ => Self::Ok,
        }
    }
}

/// How the upstream ended a stream it answered.
enum StreamEnd {
    Completed,
    Reset(h2::Reason),
    Failed,
}

impl From<Result<(), h2::Error>> for StreamEnd {
    fn from(result: Result<(), h2::Error>) -> Self {
        match result {
            Ok(()) => Self::Completed,
            Err(e) if e.is_reset() => Self::Reset(e.reason().unwrap_or(h2::Reason::NO_ERROR)),
            Err(_) => Self::Failed,
        }
    }
}

pub(super) async fn serve_connection<S>(tls: S, state: Arc<UpstreamState>)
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
        state.streams_accepted.add(1);
        tokio::spawn(serve_stream(request, respond, Arc::clone(&state)));
    }
}

async fn serve_stream(
    request: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    state: Arc<UpstreamState>,
) {
    let route = Route::from_path(request.uri().path());
    let pseudo = pseudo_header_lines(&request);
    let headers = request.headers().clone();
    let mut recv = request.into_body();
    let (body, read_error) = read_body(&mut recv).await;
    let received = body.len() as u64;
    state.request_body_bytes.add(received);
    state.stream_body_bytes.lock().unwrap().push(received);

    let end = match (route, read_error) {
        (_, Some(e)) => StreamEnd::from(Err(e)),
        (Route::Refuse, None) => {
            state.streams_refused.add(1);
            respond.send_reset(h2::Reason::REFUSED_STREAM);
            return;
        }
        (Route::Fail, None) => {
            respond.send_reset(h2::Reason::INTERNAL_ERROR);
            return;
        }
        (route, None) => match respond.send_response(ok_response(), false) {
            Err(e) => StreamEnd::from(Err(e)),
            Ok(mut send) => match route {
                Route::Echo => StreamEnd::from(send.send_data(echo_body(pseudo, &headers), true)),
                Route::Trailers => {
                    let mut trailers = http::HeaderMap::new();
                    trailers.insert("x-summary", "done".parse().unwrap());
                    StreamEnd::from(
                        send.send_data(Bytes::from_static(b"payload"), false)
                            .and_then(|()| send.send_trailers(trailers)),
                    )
                }
                Route::Hold => hold_stream(&mut send, &state).await,
                Route::Large => send_large(&mut send, &state).await,
                _ => StreamEnd::from(send.send_data(Bytes::from_static(b"ok"), true)),
            },
        },
    };

    match end {
        StreamEnd::Completed => state.streams_completed.add(1),
        StreamEnd::Reset(reason) => {
            state.reset_reasons.lock().unwrap().push(reason);
            state.streams_reset.add(1);
        }
        StreamEnd::Failed => state.streams_failed.add(1),
    }
}

fn ok_response() -> http::Response<()> {
    http::Response::builder()
        .status(200)
        .header("x-upstream", "h2")
        .body(())
        .unwrap()
}

fn echo_body(pseudo: String, headers: &http::HeaderMap) -> Bytes {
    let mut echo = pseudo.into_bytes();
    for (name, value) in headers {
        if let Ok(value) = value.to_str() {
            echo.extend_from_slice(format!("{name}: {value}\n").as_bytes());
        }
    }
    Bytes::from(echo)
}

/// Parks the stream until the release signal fires or the peer resets the
/// stream. The watch value carries the permit, so a release before the park
/// is still seen.
async fn hold_stream(send: &mut h2::SendStream<Bytes>, state: &UpstreamState) -> StreamEnd {
    let mut released_rx = state.release_tx.subscribe();
    state.streams_parked.add(1);
    let end = tokio::select! {
        released = released_rx.wait_for(|released| *released) => match released {
            Ok(_) => None,
            Err(_) => Some(StreamEnd::Failed),
        },
        reset = poll_fn(|cx| send.poll_reset(cx)) => Some(match reset {
            Ok(reason) => StreamEnd::Reset(reason),
            Err(_) => StreamEnd::Failed,
        }),
    };
    state.streams_parked.0.send_modify(|count| *count -= 1);
    match end {
        Some(end) => end,
        None => StreamEnd::from(send.send_data(Bytes::from_static(b"released"), true)),
    }
}

/// Sends [`LARGE_RESPONSE_BYTES`] one chunk at a time, each only after flow
/// control grants capacity for it, and counts every byte handed over.
async fn send_large(send: &mut h2::SendStream<Bytes>, state: &UpstreamState) -> StreamEnd {
    let chunk = Bytes::from(vec![b'x'; LARGE_CHUNK_BYTES]);
    let mut remaining = LARGE_RESPONSE_BYTES as usize;
    while remaining > 0 {
        let wanted = remaining.min(LARGE_CHUNK_BYTES);
        send.reserve_capacity(wanted);
        let granted = match poll_fn(|cx| send.poll_capacity(cx)).await {
            Some(Ok(granted)) => granted.min(wanted),
            Some(Err(e)) => return StreamEnd::from(Err(e)),
            None => return StreamEnd::Failed,
        };
        if let Err(e) = send.send_data(chunk.slice(..granted), granted == remaining) {
            return StreamEnd::from(Err(e));
        }
        state.large_response_bytes_sent.add(granted as u64);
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

/// Reads the request body to its end, and returns the bytes and the error
/// that ended the read early, if any.
async fn read_body(recv: &mut h2::RecvStream) -> (Vec<u8>, Option<h2::Error>) {
    let mut body = Vec::new();
    while let Some(chunk) = recv.data().await {
        match chunk {
            Ok(data) => {
                let _ = recv.flow_control().release_capacity(data.len());
                body.extend_from_slice(&data);
            }
            Err(e) => return (body, Some(e)),
        }
    }
    (body, None)
}
