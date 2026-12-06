//! Request body intake for the `request_body_filter` phase: byte counting,
//! the Content-Length underflow check, and the `on_stream_request_body`
//! device run.

use crate::proxy::TrafficProxy;
use crate::proxy::traffic::{BodyBytesReceived, DeclaredContentLength, RequestBodyComplete};
use bytes::Bytes;
use pingora::prelude::Session;
use pingora::{Custom, Error, Result};
use snakeway_engine::ctx::RequestCtx;
use snakeway_engine::device::core::{DevicePipeline, DeviceResult};

impl TrafficProxy {
    /// Counts the body bytes the client sent and runs the request body
    /// devices on each chunk.
    ///
    /// When `end_of_stream` is true and a `Content-Length` header was
    /// declared, the total bytes received are compared against the declared
    /// value. A mismatch means the client closed the connection or timed out
    /// before sending the full body. Forwarding a truncated body to the
    /// upstream would waste backend resources or cause incorrect behavior.
    pub(in crate::proxy) async fn filter_request_body(
        &self,
        session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut RequestCtx,
    ) -> Result<()> {
        if let Some(chunk) = body.as_ref() {
            match ctx.extensions.get_mut::<BodyBytesReceived>() {
                Some(received) => received.0 += chunk.len() as u64,
                None => {
                    ctx.extensions.insert(BodyBytesReceived(chunk.len() as u64));
                }
            }
        }

        if end_of_stream && let Some(&DeclaredContentLength(declared)) = ctx.extensions.get() {
            let received = ctx.extensions.get::<BodyBytesReceived>().map_or(0, |c| c.0);
            if received < declared {
                tracing::warn!(
                    request_id = ctx.request_id(),
                    declared,
                    received,
                    "request body underflow: client sent fewer bytes than Content-Length"
                );
                session.respond_error(400).await?;
                return Err(Error::new(Custom(
                    "request body shorter than Content-Length",
                )));
            }
        }

        if end_of_stream {
            ctx.extensions.insert(RequestBodyComplete);
        }

        let state = self.proxy_ctx.state();
        match DevicePipeline::on_stream_request_body(state.devices.all(), ctx, body, end_of_stream)
        {
            DeviceResult::Continue => Ok(()),
            DeviceResult::Respond(resp) => {
                resp.write_to_session(&mut session.downstream_session).await
            }
            DeviceResult::Error(err) => {
                tracing::error!("device error on_stream_request_body: {err}");
                Err(Error::new(Custom("device error on_stream_request_body")))
            }
        }
    }
}
