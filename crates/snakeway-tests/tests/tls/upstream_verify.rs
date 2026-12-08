use confval::source::Located;
use snakeway::testing_api::conf::types::{
    EndpointSpec, EndpointTlsSpec, ServiceRouteSpec, ServiceSpec, UpstreamSpec,
};
use snakeway_tests::conf::ConfigBuilder;
use snakeway_tests::constants::{HTTP_RESPONSE_BODY, ROUTE_PATH_API, TEST_HOST};
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::server::captured_messages;
use snakeway_tests::harness::upstream::{
    generate_expired_upstream_identity, generate_upstream_identity_for, start_https_upstream,
};

/// A hostname the test host does not match.
const BACKEND_HOST: &str = "backend.internal";

/// A verifying service for the TLS upstream on `port`, which sends `sni`
/// and trusts the certificate in `ca_file`.
fn verifying_service(port: u16, sni: &str, ca_file: std::path::PathBuf) -> ServiceSpec {
    ServiceSpec {
        name: Located::detached("api".to_string()),
        routes: vec![Located::detached(ServiceRouteSpec {
            hosts: vec![Located::detached(TEST_HOST.to_string())],
            path: Located::detached(ROUTE_PATH_API.to_string()),
            ..Default::default()
        })],
        upstreams: vec![Located::detached(UpstreamSpec {
            endpoint: Some(Located::detached(EndpointSpec {
                host: Located::detached(TEST_HOST.to_string()),
                port: Located::detached(port as i64),
                tls: Some(Located::detached(EndpointTlsSpec {
                    sni: Located::detached(sni.to_string()),
                    verify: Located::detached(true),
                    ca_file: Some(Located::detached(ca_file)),
                })),
            })),
            sock: None,
            weight: Located::detached(1),
        })],
        ..Default::default()
    }
}

/// Starts an HTTPS upstream with `identity`, trusts its certificate through
/// the upstream `ca_file`, and sends one request through a proxy that
/// verifies the upstream with `sni`. Returns the status and the body.
fn request_through_verifying_proxy(identity: (String, String), sni: &str) -> (u16, String) {
    let (cert_pem, key_pem) = identity;
    let dir = tempfile::tempdir().expect("the temp dir must be created");
    let ca_file = dir.path().join("upstream.pem");
    std::fs::write(&ca_file, &cert_pem).expect("the CA file must be written");
    let port = start_https_upstream(&cert_pem, &key_pem);
    let mut cfg = ConfigBuilder::default()
        .with_custom_ingress(vec![verifying_service(port, sni, ca_file)])
        .build();
    let srv = TestServer::start_with_bound_upstreams(&mut cfg);
    let response = srv
        .get(ROUTE_PATH_API)
        .send()
        .expect("the request must complete");
    let status = response.status().as_u16();
    (status, response.text().expect("the body must read"))
}

/// True when a captured message reports the upstream TLS failure `reason`.
fn upstream_tls_failure_logged(reason: &str) -> bool {
    captured_messages()
        .iter()
        .any(|message| message.contains("TLSHandshakeFailure") && message.contains(reason))
}

/// A trusted upstream certificate that is valid for another hostname fails
/// verification against the SNI the proxy sends, so the client gets 502.
/// The failure reason pins rustls behavior through Snakeway config.
#[test]
fn upstream_certificate_for_another_hostname_yields_502() {
    // Arrange
    let identity = generate_upstream_identity_for(BACKEND_HOST);

    // Act
    let (status, _) = request_through_verifying_proxy(identity, TEST_HOST);

    // Assert
    assert_eq!(status, 502);
    assert!(upstream_tls_failure_logged(
        "certificate not valid for name \"snakeway.test\""
    ));
}

/// The `sni` setting names the hostname the proxy verifies, so setting it
/// to the certificate's hostname lets the same upstream verify.
#[test]
fn sni_override_verifies_the_intended_hostname() {
    // Arrange
    let identity = generate_upstream_identity_for(BACKEND_HOST);

    // Act
    let (status, body) = request_through_verifying_proxy(identity, BACKEND_HOST);

    // Assert
    assert_eq!(status, 200);
    assert_eq!(body, HTTP_RESPONSE_BODY);
}

/// A trusted upstream certificate whose validity has ended fails
/// verification, so the client gets 502. The failure reason pins rustls
/// behavior through Snakeway config.
#[test]
fn expired_upstream_certificate_yields_502() {
    // Arrange
    let identity = generate_expired_upstream_identity();

    // Act
    let (status, _) = request_through_verifying_proxy(identity, TEST_HOST);

    // Assert
    assert_eq!(status, 502);
    assert!(upstream_tls_failure_logged("certificate expired"));
}
