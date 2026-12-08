use super::{EXCHANGE_TIMEOUT, QUIET_PERIOD, replay_bytes_on, with_single_upstream};
use snakeway_tests::constants::TEST_HOST;
use snakeway_tests::harness::replay::{ReadPolicy, WritePlan, replay};
use snakeway_tests::harness::upstream::CountingUpstream;
use std::io::{Read, Write};
use std::net::TcpStream;

/// The counting upstream closes the connection after every response, and the
/// proxy honors it: the next request opens a new upstream connection.
#[test]
fn upstream_connection_close_is_honored_and_not_reused() {
    // Arrange
    let counting = CountingUpstream::start_closing(QUIET_PERIOD);

    // Act
    let first = with_single_upstream(counting.port(), |proxy_port| {
        super::replay_bytes_on(
            b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\n\r\n".to_vec(),
            proxy_port,
        )
    });
    let second = with_single_upstream(counting.port(), |proxy_port| {
        super::replay_bytes_on(
            b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\n\r\n".to_vec(),
            proxy_port,
        )
    });

    // Assert
    assert_eq!(
        first.status(),
        Some(200),
        "the first request must be proxied"
    );
    assert_eq!(
        second.status(),
        Some(200),
        "the second request must be proxied"
    );
    assert_eq!(
        counting.connections(),
        2,
        "the upstream close must prevent connection reuse"
    );
}

/// Two pipelined requests on one connection: the proxy answers the first
/// request, closes the downstream connection, and never forwards the second
/// buffered request. RFC 9112 section 9.3.2 permits this, and the client
/// retries the second request on a fresh connection.
///
/// This pins Pingora's default through Snakeway config. Pingora can answer
/// pipelined requests in order when a session opts in with
/// `set_pipelining_enabled`, and Snakeway does not opt in.
#[test]
fn pipelined_second_request_is_dropped_and_connection_closes() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);
    let mut pipelined = Vec::new();
    for path in ["/api", "/api?second"] {
        piped_request(&mut pipelined, path);
    }

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        let plan = WritePlan::single(pipelined);
        replay(
            TEST_HOST,
            proxy_port,
            &plan,
            ReadPolicy::Responses(2),
            EXCHANGE_TIMEOUT,
        )
    });

    // Assert: the first pipelined response arrived complete and the
    // connection then closed. The exchange outcome describes the failed
    // second read, so the completed first response is asserted from the raw
    // stream.
    assert_eq!(
        exchange.outcome,
        snakeway_tests::harness::replay::Outcome::Closed,
        "the measured posture closes the connection after the first pipelined response"
    );
    let raw = String::from_utf8_lossy(&exchange.raw);
    assert!(
        raw.contains("HTTP/1.1 200 OK") && raw.contains("req-1"),
        "the first pipelined response must arrive complete; stream: {raw}"
    );
    assert_eq!(
        counting.requests(),
        1,
        "the measured posture forwards only the first pipelined request; forwarded {}",
        counting.requests()
    );
}

fn piped_request(out: &mut Vec<u8>, path: &str) {
    out.extend_from_slice(
        format!("GET {path} HTTP/1.1\r\nHost: snakeway.test:8080\r\n\r\n").as_bytes(),
    );
}

/// Keep-alive reuse serves a second request on the same upstream connection.
#[test]
fn keep_alive_reuse_serves_a_second_request_on_the_same_connection() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);
    let proxy_port = super::proxy_port_for_single_upstream(counting.port());

    // Act: two sequential requests on one client connection.
    let mut stream = TcpStream::connect((TEST_HOST, proxy_port)).expect("connect");
    stream
        .set_read_timeout(Some(EXCHANGE_TIMEOUT))
        .expect("read timeout");
    let mut outcomes = Vec::new();
    for expected in ["req-1", "req-2"] {
        stream
            .write_all(b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\n\r\n")
            .expect("write");
        stream.flush().expect("flush");
        let body = read_response_body(&mut stream);
        outcomes.push(body);
        let _ = expected;
    }

    // Assert
    assert_eq!(
        outcomes,
        vec!["req-1".to_string(), "req-2".to_string()],
        "both responses must arrive on the reused connection"
    );
    assert_eq!(
        counting.connections(),
        1,
        "the second request must reuse the pooled upstream connection"
    );
}

/// Reads one response body (Content-Length framed) from the stream.
fn read_response_body(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let len: usize = String::from_utf8_lossy(&buf[..end])
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let body_start = end + 4;
            while buf.len() < body_start + len {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            return String::from_utf8_lossy(&buf[body_start..body_start + len]).to_string();
        }
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

/// A client half close is handled without a panic, and the measured outcome
/// is pinned: the proxy answers the request even though the client shut the
/// write side... or closes, per the measured posture. This pins the
/// measured outcome (an observed close with no response) as Pingora
/// behavior through Snakeway config.
#[test]
fn client_half_close_is_handled_without_a_panic() {
    // Arrange
    let counting = CountingUpstream::start(QUIET_PERIOD);
    let plan = WritePlan::single(b"GET /api HTTP/1.1\r\nHost: snakeway.test:8080\r\n\r\n".to_vec())
        .with_half_close();

    // Act
    let exchange = with_single_upstream(counting.port(), |proxy_port| {
        replay(
            TEST_HOST,
            proxy_port,
            &plan,
            ReadPolicy::OneResponse,
            EXCHANGE_TIMEOUT,
        )
    });

    // Assert
    assert_eq!(
        exchange.outcome,
        snakeway_tests::harness::replay::Outcome::Closed,
        "the measured half close outcome is an observed close; got: {:?}",
        exchange.outcome
    );
}

/// The replay helper the module keeps for the lifecycle probes that read
/// raw exchanges: raw bytes at a fixed port.
#[allow(dead_code)]
fn raw_exchange(bytes: &[u8], port: u16) -> super::Exchange {
    replay_bytes_on(bytes.to_vec(), port)
}
