use super::{start_h2_proxy, upstream_service};
use snakeway_tests::constants::{CERT_ORIGIN_CA_PEM, TEST_HOST};
use snakeway_tests::harness::TestServer;
use snakeway_tests::harness::upstream::helloworld::HelloRequest;
use snakeway_tests::harness::upstream::helloworld::greeter_client::GreeterClient;
use snakeway_tests::harness::upstream::{
    GRPC_FAILING_NAME, GRPC_FAILURE_MESSAGE, GRPC_STREAM_REPLIES, start_grpc_upstream,
};
use tonic::transport::{Certificate, Channel, ClientTlsConfig};

/// Starts a proxy in front of the gRPC upstream and returns it with a
/// runtime and a connected greeter client.
fn greeter_through_proxy() -> (TestServer, tokio::runtime::Runtime, GreeterClient<Channel>) {
    let srv = start_h2_proxy(upstream_service(start_grpc_upstream(), true));
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let ca_pem = std::fs::read(CERT_ORIGIN_CA_PEM).expect("the test CA must be readable");
    let tls = ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(ca_pem))
        .domain_name(TEST_HOST);
    let channel = rt.block_on(async {
        Channel::from_shared(format!("https://{}", srv.https_addr()))
            .expect("the endpoint must parse")
            .tls_config(tls)
            .expect("the TLS config must apply")
            .connect()
            .await
            .expect("the channel must connect")
    });
    (srv, rt, GreeterClient::new(channel))
}

/// Every reply of a server streaming call reaches the client in order, and
/// the stream ends with an OK status, which arrives in the response
/// trailers. This pins Pingora behavior through Snakeway config.
#[test]
fn server_streaming_grpc_call_is_proxied() {
    // Arrange
    let (_srv, rt, mut client) = greeter_through_proxy();
    let request = HelloRequest {
        name: "Snakeway".into(),
    };

    // Act
    let replies = rt.block_on(async {
        let mut stream = client
            .say_hello_stream(request)
            .await
            .expect("the call must start")
            .into_inner();
        let mut messages = Vec::new();
        while let Some(reply) = stream.message().await.expect("the stream must end OK") {
            messages.push(reply.message);
        }
        messages
    });

    // Assert
    let expected = (1..=GRPC_STREAM_REPLIES)
        .map(|n| format!("Hello {n}, Snakeway"))
        .collect::<Vec<_>>();
    assert_eq!(replies, expected);
}

/// An error status from the upstream reaches the client with its code and
/// message. This pins Pingora behavior through Snakeway config.
#[test]
fn upstream_grpc_error_status_reaches_the_client() {
    // Arrange
    let (_srv, rt, mut client) = greeter_through_proxy();
    let request = HelloRequest {
        name: GRPC_FAILING_NAME.into(),
    };

    // Act
    let outcome = rt.block_on(client.say_hello(request));

    // Assert
    let status = outcome.expect_err("the call must fail");
    assert_eq!(status.code(), tonic::Code::PermissionDenied);
    assert_eq!(status.message(), GRPC_FAILURE_MESSAGE);
}
