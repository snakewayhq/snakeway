use crate::proxy::TrafficProxy;
use pingora::{Error, ErrorSource};
use snakeway_engine::ctx::RequestCtx;
use snakeway_engine::traffic::UpstreamOutcome;

impl TrafficProxy {
    /// Finalizes the request guard by reporting success or failure to the traffic manager.
    ///
    /// This method determines the outcome of the request based on the upstream response
    /// and circuit breaker configuration. It marks the request as successful or failed,
    /// which updates the circuit breaker state for the selected upstream.
    ///
    /// Success criteria:
    /// - No transport error occurred
    /// - HTTP status < 500 (if count_http_5xx_as_failure is true)
    /// - Any status code (if count_http_5xx_as_failure is false)
    ///
    /// A request with no upstream outcome that ended on a downstream error,
    /// such as a malformed body or a client that went away, records neither:
    /// the upstream did not cause the error, and it never answered.
    ///
    /// This is called from the logging hook to ensure it runs after all other processing.
    pub(crate) fn finalize_admission_guard(&self, ctx: &mut RequestCtx, e: Option<&Error>) {
        let (service_id, _) = match ctx.selected_upstream.as_ref() {
            Some(v) => v,
            None => return,
        };

        let guard = match ctx.admission_guard.as_mut() {
            Some(g) => g,
            None => return,
        };

        if ctx.upstream_outcome.is_none()
            && e.is_some_and(|err| err.esource() == &ErrorSource::Downstream)
        {
            guard.release();
            return;
        }

        let success = match ctx.upstream_outcome {
            Some(UpstreamOutcome::Transport(failure)) => {
                tracing::debug!(
                    service = %service_id,
                    failure = ?failure,
                    "upstream transport failure"
                );
                false
            }

            Some(UpstreamOutcome::HttpStatus(code)) => {
                let count_5xx = self
                    .proxy_ctx
                    .traffic_manager
                    .count_http_5xx_as_failure(service_id)
                    .unwrap_or(true);

                if count_5xx { code < 500 } else { true }
            }

            Some(UpstreamOutcome::Success) => true,

            // An unset outcome means the attempt never reached a response,
            // for example a selection or peer build failure. The switched
            // tunnel path records an explicit success, so nothing legitimate
            // lands here.
            None => false,
        };

        if success {
            guard.success();
        } else {
            guard.failure();
        }
    }

    /// Releases the admission guard of an attempt that Pingora is about to
    /// retry. A retry follows a stale pooled connection, which the upstream
    /// closed while it was idle in the pool, so the attempt records no
    /// outcome against the upstream. Settling it here, before the retry
    /// selects an upstream, keeps the false failure out of the health check
    /// that the selection reads.
    pub(crate) fn release_admission_guard_for_retry(&self, ctx: &mut RequestCtx, e: &Error) {
        if !e.retry() {
            return;
        }
        if let Some(mut guard) = ctx.admission_guard.take() {
            guard.release();
        }
    }
}
