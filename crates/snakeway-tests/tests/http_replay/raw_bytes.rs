//! Raw byte attacks on line endings and non UTF-8 bytes (R7).
//!
//! Each fixture is sent byte exact. The measured outcome is pinned with the
//! counting upstream, so a rejection is paired with proof the request never
//! reached the upstream.

use super::{QUIET_PERIOD, replay_bytes_on, with_single_upstream};
use snakeway_tests::harness::upstream::CountingUpstream;

/// Bare CR line endings are rejected with 400, and no request reaches the
/// upstream. This pins Pingora behavior through Snakeway config.
#[test]
fn bare_cr_line_endings_are_rejected() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(
            super::raw_fixture_bytes("raw/lineendings/bare_cr.http"),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "bare CR line endings must be rejected; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        0,
        "a rejected request must not reach the upstream"
    );
}

/// Bare LF line endings are accepted and the request is forwarded. This
/// pins Pingora behavior through Snakeway config.
#[test]
fn bare_lf_line_endings_are_forwarded() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(
            super::raw_fixture_bytes("raw/lineendings/bare_lf.http"),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "bare LF line endings are tolerated and forwarded; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        1,
        "the forwarded request must reach the upstream exactly once"
    );
}

/// Mixed CRLF, bare LF, and bare CR endings are rejected with 400.
#[test]
fn mixed_line_endings_are_rejected() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(
            super::raw_fixture_bytes("raw/lineendings/mixed_endings.http"),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "mixed line endings must be rejected; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        0,
        "a rejected request must not reach the upstream"
    );
}

/// Non UTF-8 bytes in a header value are rejected with 400.
#[test]
fn non_utf8_header_bytes_are_rejected() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(
            super::raw_fixture_bytes("raw/lineendings/header_non_utf8.http"),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "non UTF-8 header bytes must be rejected; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        0,
        "a rejected request must not reach the upstream"
    );
}

/// Non UTF-8 bytes in the path are rejected with 400.
#[test]
fn non_utf8_path_bytes_are_rejected() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(
            super::raw_fixture_bytes("raw/lineendings/path_non_utf8.http"),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "non UTF-8 path bytes must be rejected; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        0,
        "a rejected request must not reach the upstream"
    );
}
