---
title: Circuit Breaker
---

The circuit breaker protects your services by stopping traffic to failing upstreams.
It is configured inside a [service](services.md) block.

## State Transitions

The circuit breaker operates in three states:

1. **Closed** (normal operation).
   Requests flow to the upstream.
   When consecutive failures reach the `failure_threshold`, the circuit transitions to Open.
2. **Open** (blocking).
   All requests are rejected immediately.
   After `open_duration_milliseconds` elapses, the circuit transitions to HalfOpen.
3. **HalfOpen** (probing).
   A limited number of probe requests (`half_open_max_requests`) are allowed through.
   If `success_threshold` probes succeed, the circuit closes again.
   If any probe fails, the circuit reopens.

The `circuit_breaker` block is optional.
When it is omitted, the circuit breaker runs with the defaults listed in the field table below.

```hcl
circuit_breaker = {
  # Turn on the circuit breaker.
  enable                     = false

  # Failures before tripping to Open.
  failure_threshold          = 5

  # Milliseconds the circuit stays Open.
  open_duration_milliseconds = 10000

  # Probe requests allowed in HalfOpen.
  half_open_max_requests     = 1

  # Successful probes needed to close the circuit.
  success_threshold          = 2

  # Count HTTP 5xx responses as failures.
  count_http_5xx_as_failure  = true
}
```

## What Counts as a Failure

The circuit breaker and the [health check](services.md) count the same failures.
A failure is a transport error with the upstream, such as a refused connection, a timeout, or a connection that closes before the response ends.
A stream that an HTTP/2 upstream refuses is also a failure.
A 5xx response is a failure when `count_http_5xx_as_failure` is `true`.
This field is in the `circuit_breaker` block and defaults to `true`, so the health check counts a 5xx response as a failure even when the circuit breaker is off.

A client that sends its full request and then closes the connection before the upstream answers also causes a failure.
The upstream received the whole request and did not answer while the client waited.

Some requests end without an outcome for the upstream, so you will not see them as failures.
A request ends this way when the client sends a malformed request, stops sending its body for longer than `client_body_timeout_seconds`, or closes the connection before it sends the full request.
An attempt on a pooled connection that the upstream closed while it was idle also ends this way.
Snakeway retries that attempt on a new connection when the request is idempotent, such as `GET`.
Snakeway does not retry a `POST`, so the client receives a 502.

## Fields

| Field | Type | Default | Description |
|---|---|---|---|
| `enable` | `boolean` | `false` | Turn on the circuit breaker. When `false`, the circuit never opens, and a [health check](services.md) removes an unhealthy upstream only until `unhealthy_cooldown_seconds` ends. |
| `failure_threshold` | `integer` | `5` | Number of consecutive failures (transport errors or 5xx) in the Closed state before tripping the circuit to Open. |
| `open_duration_milliseconds` | `integer` | `10000` | How long, in milliseconds, the circuit remains Open before transitioning to HalfOpen. |
| `half_open_max_requests` | `integer` | `1` | How many simultaneous probe requests are allowed while in the HalfOpen state. |
| `success_threshold` | `integer` | `2` | How many successful probes are required in HalfOpen to close the circuit again. |
| `count_http_5xx_as_failure` | `boolean` | `true` | Whether HTTP 5xx responses from the upstream count as failures for the circuit breaker. |
