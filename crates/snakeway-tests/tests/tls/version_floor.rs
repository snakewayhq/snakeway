use super::{start_tls_proxy, tls_port};
use snakeway_tests::harness::tls_probe::{
    LegacyVersion, ProbeOutcome, handshake, probe_legacy_client_hello,
};

/// The fatal `protocol_version` alert (RFC 8446 section 6.2).
const PROTOCOL_VERSION_ALERT: ProbeOutcome = ProbeOutcome::Alert {
    level: 2,
    description: 70,
};

/// A TLS 1.0 ClientHello gets a fatal protocol_version alert. This pins
/// rustls behavior through Snakeway config.
#[test]
fn tls_1_0_client_hello_gets_a_protocol_version_alert() {
    // Arrange
    let srv = start_tls_proxy(false);

    // Act
    let outcome = probe_legacy_client_hello(tls_port(&srv), LegacyVersion::Tls10);

    // Assert
    assert_eq!(outcome, PROTOCOL_VERSION_ALERT);
}

/// A TLS 1.1 ClientHello gets a fatal protocol_version alert. This pins
/// rustls behavior through Snakeway config.
#[test]
fn tls_1_1_client_hello_gets_a_protocol_version_alert() {
    // Arrange
    let srv = start_tls_proxy(false);

    // Act
    let outcome = probe_legacy_client_hello(tls_port(&srv), LegacyVersion::Tls11);

    // Assert
    assert_eq!(outcome, PROTOCOL_VERSION_ALERT);
}

/// A client limited to TLS 1.2 completes the handshake at TLS 1.2.
#[test]
fn tls_1_2_client_completes_the_handshake() {
    // Arrange
    let srv = start_tls_proxy(false);

    // Act
    let negotiated = handshake(tls_port(&srv), &rustls::version::TLS12, &[]);

    // Assert
    assert_eq!(
        negotiated.map(|n| n.version),
        Ok(rustls::ProtocolVersion::TLSv1_2)
    );
}

/// A client limited to TLS 1.3 completes the handshake at TLS 1.3.
#[test]
fn tls_1_3_client_completes_the_handshake() {
    // Arrange
    let srv = start_tls_proxy(false);

    // Act
    let negotiated = handshake(tls_port(&srv), &rustls::version::TLS13, &[]);

    // Assert
    assert_eq!(
        negotiated.map(|n| n.version),
        Ok(rustls::ProtocolVersion::TLSv1_3)
    );
}
