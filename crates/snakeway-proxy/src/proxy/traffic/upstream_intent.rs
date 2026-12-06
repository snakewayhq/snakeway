//! Shapes the upstream request from the device-visible request context.

use crate::proxy::traffic::headers::write_back_request_headers;
use http::{Version, header};
use pingora::http::RequestHeader;
use pingora::{Custom, Error};
use snakeway_engine::ctx::RequestCtx;
use snakeway_engine::traffic::ProtocolMode;
use snakeway_observability::RequestHeaderInjector;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Applies the request context's upstream intent to the outgoing request.
pub(in crate::proxy) fn apply_upstream_intent(
    upstream: &mut RequestHeader,
    ctx: &RequestCtx,
) -> pingora::Result<()> {
    upstream.set_method(ctx.method().to_owned());
    // Using try_from(String) is intentional.
    // It hands the buffer to the Uri without a copy.
    upstream.set_uri(
        http::Uri::try_from(ctx.upstream_uri())
            .map_err(|_| Error::new(Custom("invalid upstream uri")))?,
    );

    // Device header ops live on `ctx`, so the upstream request
    // headers are rebuilt from it.
    write_back_request_headers(upstream, ctx.headers())?;

    let protocol_mode = ctx
        .protocol_mode
        .ok_or_else(|| Error::new(Custom("protocol mode not resolved")))?;
    shape_for_protocol(
        upstream,
        protocol_mode,
        ctx.upstream_authority(),
        ctx.downstream_authority(),
    )?;

    if ctx.is_upgrade_req() {
        // Upgrade is an HTTP/1.1 mechanism (HTTP/2 forbids it)
        upstream.set_version(Version::HTTP_11);

        // Some upstreams reject the upgrade when these headers are absent, so set them
        // unconditionally. Values the client sent are replaced.
        upstream.insert_header(header::UPGRADE, "websocket")?;
        upstream.insert_header(header::CONNECTION, "Upgrade")?;
    }

    // Inject W3C Trace Context into upstream request headers so
    // the upstream service can continue the distributed trace.
    opentelemetry::global::get_text_map_propagator(|prop| {
        prop.inject_context(
            &tracing::Span::current().context(),
            &mut RequestHeaderInjector(upstream),
        );
    });

    Ok(())
}

/// Sets the upstream Host and removes the fields the upstream protocol does
/// not allow.
///
/// For end-to-end HTTP/2 the Host comes from the upstream authority set in
/// upstream_peer and overrides any client Host. For HTTP/1.1 the client Host
/// stays, and an HTTP/2 client's `:authority` fills it in when it is absent.
fn shape_for_protocol(
    upstream: &mut RequestHeader,
    protocol_mode: ProtocolMode,
    upstream_authority: Option<&str>,
    downstream_authority: Option<&str>,
) -> pingora::Result<()> {
    match protocol_mode {
        ProtocolMode::Http2EndToEnd => {
            let authority = upstream_authority
                .ok_or_else(|| Error::new(Custom("missing upstream authority for h2")))?;
            upstream.insert_header(header::HOST, authority)?;
        }
        ProtocolMode::Http1 => {
            // HTTP/2 allows `te: trailers`, but TE is hop-by-hop in HTTP/1.1
            // (RFC 9110 §7.6.1), so it must not reach an HTTP/1.1 upstream.
            upstream.remove_header(&header::TE);
            if !upstream.headers.contains_key(header::HOST) {
                // An HTTP/2 downstream request carries its authority in
                // the `:authority` pseudo-header, which never appears in
                // the rebuilt header map.
                // HTTP/1.1 requires Host (RFC 9112 §3.2), so derive it
                // from the request authority.
                let authority = downstream_authority
                    .ok_or_else(|| Error::new(Custom("missing authority for h1 upstream Host")))?;
                upstream.insert_header(header::HOST, authority)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::Method;

    const CLIENT_HOST: &str = "client.test";
    const UPSTREAM_AUTHORITY: &str = "upstream.test:8443";
    const DOWNSTREAM_AUTHORITY: &str = "client.test:443";

    fn request_with(headers: &[(&'static str, &'static str)]) -> RequestHeader {
        let mut request = RequestHeader::build(Method::GET, b"/", None).unwrap();
        for (name, value) in headers {
            request.append_header(*name, *value).unwrap();
        }
        request
    }

    fn values(request: &RequestHeader, name: &str) -> Vec<String> {
        request
            .headers
            .get_all(name)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn http1_upstream_loses_te_and_keeps_the_client_host() {
        // Arrange
        let mut request = request_with(&[("host", CLIENT_HOST), ("te", "trailers")]);

        // Act
        shape_for_protocol(&mut request, ProtocolMode::Http1, None, None).unwrap();

        // Assert
        assert!(values(&request, "te").is_empty());
        assert_eq!(values(&request, "host"), [CLIENT_HOST]);
    }

    #[test]
    fn http1_upstream_gets_host_from_the_downstream_authority() {
        // Arrange
        let mut request = request_with(&[("te", "trailers")]);

        // Act
        shape_for_protocol(
            &mut request,
            ProtocolMode::Http1,
            Some(UPSTREAM_AUTHORITY),
            Some(DOWNSTREAM_AUTHORITY),
        )
        .unwrap();

        // Assert
        assert!(values(&request, "te").is_empty());
        assert_eq!(values(&request, "host"), [DOWNSTREAM_AUTHORITY]);
    }

    #[test]
    fn http1_upstream_without_any_authority_is_an_error() {
        // Arrange
        let mut request = request_with(&[]);

        // Act
        let result = shape_for_protocol(&mut request, ProtocolMode::Http1, None, None);

        // Assert
        assert!(result.is_err());
    }

    #[test]
    fn h2_upstream_keeps_te_and_gets_the_upstream_authority() {
        // Arrange
        let mut request = request_with(&[("host", CLIENT_HOST), ("te", "trailers")]);

        // Act
        shape_for_protocol(
            &mut request,
            ProtocolMode::Http2EndToEnd,
            Some(UPSTREAM_AUTHORITY),
            Some(DOWNSTREAM_AUTHORITY),
        )
        .unwrap();

        // Assert
        assert_eq!(values(&request, "te"), ["trailers"]);
        assert_eq!(values(&request, "host"), [UPSTREAM_AUTHORITY]);
    }

    #[test]
    fn h2_upstream_without_an_upstream_authority_is_an_error() {
        // Arrange
        let mut request = request_with(&[("te", "trailers")]);

        // Act
        let result = shape_for_protocol(
            &mut request,
            ProtocolMode::Http2EndToEnd,
            None,
            Some(DOWNSTREAM_AUTHORITY),
        );

        // Assert
        assert!(result.is_err());
    }
}
