use http::{HeaderMap, StatusCode};

/// Declared Content-Length from the request headers, stored in extensions
/// during `request_filter` for comparison at end-of-stream.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DeclaredContentLength(pub u64);

/// Running total of body bytes received from the downstream client,
/// updated per-chunk in `request_body_filter`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodyBytesReceived(pub u64);

/// Marks that the downstream client sent its full request body, stored in
/// extensions at end of stream in `request_body_filter`. A request with no
/// body is marked too.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RequestBodyComplete;

/// Snapshot of the upstream response status and headers, stored in extensions
/// during `upstream_response_filter` for use by `upstream_response_body_filter`.
#[derive(Debug, Clone)]
pub(crate) struct UpstreamResponseSnapshot {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
}
