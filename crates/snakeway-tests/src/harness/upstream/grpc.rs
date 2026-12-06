//! gRPC upstream starter (tonic).

use crate::constants::{CERT_SERVER_KEY, CERT_SERVER_PEM};
use std::thread;

pub mod helloworld {
    tonic::include_proto!("helloworld");
}

/// The name that makes the greeter answer with an error status.
pub const GRPC_FAILING_NAME: &str = "fail";

/// The message of the error status the greeter answers for
/// [`GRPC_FAILING_NAME`].
pub const GRPC_FAILURE_MESSAGE: &str = "the greeter refuses this name";

/// How many replies the server streaming call sends.
pub const GRPC_STREAM_REPLIES: usize = 3;

pub fn start_grpc_upstream() -> u16 {
    use tokio_stream::wrappers::TcpListenerStream;
    use tonic::transport::{Identity, Server, ServerTlsConfig};
    use tonic::{Request, Response, Status};

    use helloworld::greeter_server::{Greeter, GreeterServer};
    use helloworld::{HelloReply, HelloRequest};

    #[derive(Default)]
    struct GreeterSvc;

    #[tonic::async_trait]
    impl Greeter for GreeterSvc {
        async fn say_hello(
            &self,
            req: Request<HelloRequest>,
        ) -> Result<Response<HelloReply>, Status> {
            let name = req.into_inner().name;
            if name == GRPC_FAILING_NAME {
                return Err(Status::permission_denied(GRPC_FAILURE_MESSAGE));
            }
            Ok(Response::new(HelloReply {
                message: format!("Hello, {name}"),
            }))
        }

        type SayHelloStreamStream =
            tokio_stream::Iter<std::vec::IntoIter<Result<HelloReply, Status>>>;

        /// Sends [`GRPC_STREAM_REPLIES`] numbered replies.
        async fn say_hello_stream(
            &self,
            req: Request<HelloRequest>,
        ) -> Result<Response<Self::SayHelloStreamStream>, Status> {
            let name = req.into_inner().name;
            let replies = (1..=GRPC_STREAM_REPLIES)
                .map(|n| {
                    Ok(HelloReply {
                        message: format!("Hello {n}, {name}"),
                    })
                })
                .collect::<Vec<_>>();
            Ok(Response::new(tokio_stream::iter(replies)))
        }
    }

    // Tonic's TLS needs a process-level rustls provider. The proxy installs
    // the ring provider too, so an upstream started before the proxy must
    // not depend on the proxy to do it first.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let (listener, port) = super::plain::bind_ephemeral();
    listener
        .set_nonblocking(true)
        .expect("failed to set nonblocking");

    thread::spawn(move || {
        // Load TLS identity (server cert + key)
        let cert = std::fs::read(CERT_SERVER_PEM).expect("failed to read server.pem");
        let key = std::fs::read(CERT_SERVER_KEY).expect("failed to read server.key");

        let identity = Identity::from_pem(cert, key);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener =
                tokio::net::TcpListener::from_std(listener).expect("failed to adopt listener");
            Server::builder()
                .tls_config(ServerTlsConfig::new().identity(identity))
                .expect("failed to configure TLS")
                .add_service(GreeterServer::new(GreeterSvc))
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .expect("gRPC server failed");
        });
    });

    port
}
