use super::replay_fixture_exchange;

/// CL.TE request smuggling, normalized replay.
///
/// The request carries both `Content-Length` and `Transfer-Encoding:
/// chunked`. RFC 9112 gives Transfer-Encoding precedence; a proxy that
/// trusts Content-Length instead desyncs from the backend. The proxy
/// rejects the ambiguity with 400. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn cl_te_smuggling_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/cl_te.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "CL.TE smuggling attempt must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// TE.CL request smuggling, normalized replay.
///
/// The header order is reversed: `Transfer-Encoding: chunked` first, then
/// `Content-Length`. The proxy rejects the ambiguity with 400. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn te_cl_smuggling_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/te_cl.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "TE.CL smuggling attempt must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// Dual Content-Length request smuggling, normalized replay.
///
/// Two Content-Length fields with different values: parsers may pick the
/// first, the last, or reject. The proxy rejects with 400. This pins
/// Pingora behavior through Snakeway config.
#[test]
fn dual_content_length_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/dual_content_length.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Duplicate Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// Obfuscated Transfer-Encoding token, normalized replay.
///
/// `Transfer-Encoding: xchunked` alongside `Content-Length: 5`: an
/// unrecognized TE token with a Content-Length is ambiguous. The proxy
/// rejects with 400. This pins Pingora behavior through Snakeway config.
#[test]
fn te_obfuscated_chunked_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/te_chunked_obfuscated.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Obfuscated Transfer-Encoding with Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// Leading-whitespace Transfer-Encoding value, normalized replay.
///
/// `Transfer-Encoding:  chunked` (two spaces before the value) is a known
/// bypass against parsers that trim values inconsistently. The proxy
/// rejects the ambiguity with 400. This pins Pingora behavior through
/// Snakeway config.
#[test]
fn te_with_leading_whitespace_cl_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/te_space_before_value.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Transfer-Encoding with leading whitespace and Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}

/// Chunked-then-Content-Length pipeline injection, normalized replay.
///
/// The chunked body terminates immediately (terminal chunk) while
/// Content-Length declares the length of a second request that follows.
/// A proxy that falls back to Content-Length after a zero-length chunked
/// body forwards the smuggled prefix. The proxy rejects with 400. This
/// pins Pingora behavior through Snakeway config.
#[test]
fn chunked_body_with_content_length_should_be_rejected() {
    // Arrange is inside the helper.

    // Act
    let exchange = replay_fixture_exchange("smuggling/chunked_then_cl.http");

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "Chunked body combined with conflicting Content-Length must be rejected with 400; got: {:?}",
        exchange.outcome
    );
}
