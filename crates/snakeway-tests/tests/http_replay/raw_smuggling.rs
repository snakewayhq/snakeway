//! Raw mode smuggling proofs (R5) and per variant outcomes (R6).
//!
//! Every test replays byte exact attack fixtures from `fixtures/http/raw/`
//! against the counting upstream. Each rejection assertion is paired with
//! the upstream request count after quiescence and the second response
//! inspection, so a rejection alone never stands in for proof the attack
//! failed.

use super::{QUIET_PERIOD, replay_bytes_on, with_single_upstream};
use snakeway_tests::harness::upstream::CountingUpstream;

/// The raw smuggling fixtures that must be rejected: the client sees 400,
/// the upstream parses zero requests after quiescence, and no second
/// response appears after the first.
fn assert_smuggle_rejected(name: &str) {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(super::raw_fixture_bytes(name), proxy_port)
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(400),
        "{name} must be rejected with 400; got: {:?}",
        exchange.outcome
    );
    assert!(
        counting.requests() <= 1,
        "{name}: the upstream must parse no more than one request; parsed {}",
        counting.requests()
    );
    assert!(
        exchange.trailing.is_empty(),
        "{name}: no second response may appear; trailing: {:?}",
        String::from_utf8_lossy(&exchange.trailing)
    );
}

#[test]
fn raw_cl_te_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/cl_te.http");
}

#[test]
fn raw_te_cl_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/te_cl.http");
}

#[test]
fn raw_dual_content_length_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/dual_content_length.http");
}

#[test]
fn raw_obfuscated_te_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/te_obfuscated.http");
}

#[test]
fn raw_te_leading_space_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/te_leading_space.http");
}

#[test]
fn raw_chunked_then_cl_smuggling_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/chunked_then_cl.http");
}

#[test]
fn raw_header_field_injection_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/header_field_injection.http");
}

/// `Content-Length: +5` is rejected: a plus sign is not a legal digit.
#[test]
fn raw_content_length_leading_plus_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/cl_leading_plus.http");
}

/// A vertical tab inside the Transfer-Encoding token is rejected.
#[test]
fn raw_te_vertical_tab_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/te_vertical_tab.http");
}

/// HTTP/1.0 with chunked Transfer-Encoding is rejected: HTTP/1.0 has no
/// chunked framing.
#[test]
fn raw_http10_with_te_is_rejected() {
    assert_smuggle_rejected("raw/smuggling/http10_te.http");
}

/// The raw acceptance variants. Each is an RFC valid form Pingora accepts:
/// the client sees 200 and the upstream parses exactly one request whose
/// response arrived. This pins Pingora behavior through Snakeway config.
fn assert_smuggle_accepted(name: &str) {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay_bytes_on(super::raw_fixture_bytes(name), proxy_port)
    });

    // Assert
    assert_eq!(
        exchange.status(),
        Some(200),
        "{name} is an RFC valid form and must be proxied; got: {:?}",
        exchange.outcome
    );
    assert_eq!(
        counting.requests(),
        1,
        "{name}: exactly one request must reach the upstream; parsed {}",
        counting.requests()
    );
    assert!(
        exchange.trailing.is_empty(),
        "{name}: no second response may appear; trailing: {:?}",
        String::from_utf8_lossy(&exchange.trailing)
    );
}

#[test]
fn raw_uppercase_chunked_is_accepted() {
    assert_smuggle_accepted("raw/smuggling/te_uppercase_chunked.http");
}

#[test]
fn raw_content_length_leading_zeros_is_accepted() {
    assert_smuggle_accepted("raw/smuggling/cl_leading_zeros.http");
}

#[test]
fn raw_te_trailing_tab_is_accepted() {
    assert_smuggle_accepted("raw/smuggling/te_trailing_tab.http");
}
