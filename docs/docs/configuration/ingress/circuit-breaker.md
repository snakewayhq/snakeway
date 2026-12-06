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
  failure_threshold          = 3

  # Milliseconds the circuit stays Open.
  open_duration_milliseconds = 10000

  # Probe requests allowed in HalfOpen.
  half_open_max_requests     = 1

  # Successful probes needed to close the circuit.
  success_threshold          = 2

  # Count HTTP 5xx responses as failures.
  count_http_5xx_as_failure  = false
}
```

## What Counts as a Failure

The circuit breaker and the [health check](services.md) count the same failures.
A failure is a transport error with the upstream, such as a refused connection, a timeout, or a connection that closes before the response ends.
A 5xx response is a failure when `count_http_5xx_as_failure` is `true`.

Some requests end without an outcome for the upstream, so you will not see them as failures.
A request ends this way when the client sends a malformed request or closes the connection before the upstream answers.
An attempt on a pooled connection that the upstream closed while it was idle also ends this way when Snakeway retries the request on a new connection.
Snakeway retries only idempotent requests, such as `GET`, so the same attempt for a `POST` counts as a failure.

## Fields

| Field | Type | Default | Description |
|---|---|---|---|
| `enable` | `boolean` | `false` | Turn on the circuit breaker. When `false`, the circuit never opens, and a [health check](services.md) removes an unhealthy upstream only until `unhealthy_cooldown_seconds` ends. |
| `failure_threshold` | `integer` | `5` | Number of consecutive failures (transport errors or 5xx) in the Closed state before tripping the circuit to Open. |
| `open_duration_milliseconds` | `integer` | `10000` | How long, in milliseconds, the circuit remains Open before transitioning to HalfOpen. |
| `half_open_max_requests` | `integer` | `1` | How many simultaneous probe requests are allowed while in the HalfOpen state. |
| `success_threshold` | `integer` | `2` | How many successful probes are required in HalfOpen to close the circuit again. |
| `count_http_5xx_as_failure` | `boolean` | `true` | Whether HTTP 5xx responses from the upstream count as failures for the circuit breaker. |
