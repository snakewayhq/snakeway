use crate::proxy::TrafficProxy;
use crate::proxy::traffic::RequestBodyComplete;
use pingora::{Error, ErrorSource, RetryType};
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
    /// A request with no upstream outcome that ended on a downstream error
    /// before the client sent its full body, such as a malformed body or a
    /// client that went away mid body, records neither. The upstream did not
    /// cause the error, and it never answered. After the full body, a client
    /// that went away was waiting on the upstream, so the attempt counts as
    /// a failure.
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
            && ended_by_client_before_full_request(
                ctx.extensions.get::<RequestBodyComplete>().is_some(),
                e,
            )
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

    /// Releases the admission guard of an attempt that failed on a stale
    /// pooled connection, which the upstream closed while it was idle in the
    /// pool. Pingora marks such an error as retryable only on a reused
    /// connection. The attempt records no outcome against the upstream,
    /// whether or not Pingora retries the request. Any other failed attempt
    /// keeps its guard, so the next selection or the logging hook records
    /// the failure.
    pub(crate) fn release_admission_guard_if_stale_connection(
        &self,
        ctx: &mut RequestCtx,
        e: &Error,
        client_reused: bool,
    ) {
        if !failed_on_stale_pooled_connection(e, client_reused) {
            return;
        }
        if let Some(mut guard) = ctx.admission_guard.take() {
            guard.release();
        }
    }
}

/// Whether a request ended on a downstream error before the client sent its
/// full request. `body_complete` tells whether the client sent its full body.
fn ended_by_client_before_full_request(body_complete: bool, e: Option<&Error>) -> bool {
    !body_complete && e.is_some_and(|err| err.esource() == &ErrorSource::Downstream)
}

/// Whether an attempt failed on a pooled connection that the upstream closed
/// while it was idle. Pingora marks such an error as retryable only on a
/// reused connection.
fn failed_on_stale_pooled_connection(e: &Error, client_reused: bool) -> bool {
    client_reused && e.retry == RetryType::ReusedOnly
}

#[cfg(test)]
mod tests {
    use super::{ended_by_client_before_full_request, failed_on_stale_pooled_connection};
    use pingora::{Error, ErrorType, RetryType};

    fn error_with_retry(retry: RetryType) -> Box<Error> {
        let mut e = Error::new(ErrorType::ConnectionClosed);
        e.retry = retry;
        e
    }

    #[test]
    fn downstream_error_before_the_full_body_is_ended_by_the_client() {
        // Arrange
        let e = Error::new(ErrorType::ConnectionClosed).into_down();

        // Act
        let ended = ended_by_client_before_full_request(false, Some(&e));

        // Assert
        assert!(ended);
    }

    #[test]
    fn downstream_error_after_the_full_body_is_not_ended_by_the_client() {
        // Arrange
        let e = Error::new(ErrorType::ConnectionClosed).into_down();

        // Act
        let ended = ended_by_client_before_full_request(true, Some(&e));

        // Assert
        assert!(!ended);
    }

    #[test]
    fn upstream_error_before_the_full_body_is_not_ended_by_the_client() {
        // Arrange
        let e = Error::new(ErrorType::ConnectionClosed).into_up();

        // Act
        let ended = ended_by_client_before_full_request(false, Some(&e));

        // Assert
        assert!(!ended);
    }

    #[test]
    fn request_without_an_error_is_not_ended_by_the_client() {
        // Arrange
        let body_complete = false;

        // Act
        let ended = ended_by_client_before_full_request(body_complete, None);

        // Assert
        assert!(!ended);
    }

    #[test]
    fn reused_only_error_on_a_reused_connection_is_a_stale_pooled_connection() {
        // Arrange
        let e = error_with_retry(RetryType::ReusedOnly);

        // Act
        let stale = failed_on_stale_pooled_connection(&e, true);

        // Assert
        assert!(stale);
    }

    #[test]
    fn reused_only_error_on_a_new_connection_is_not_a_stale_pooled_connection() {
        // Arrange
        let e = error_with_retry(RetryType::ReusedOnly);

        // Act
        let stale = failed_on_stale_pooled_connection(&e, false);

        // Assert
        assert!(!stale);
    }

    #[test]
    fn decided_retry_on_a_reused_connection_is_not_a_stale_pooled_connection() {
        // Arrange
        let e = error_with_retry(RetryType::Decided(true));

        // Act
        let stale = failed_on_stale_pooled_connection(&e, true);

        // Assert
        assert!(!stale);
    }
}
