use crate::execution::traffic::{ServiceId, TrafficManager};
use crate::runtime::UpstreamId;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug)]
pub struct AdmissionGuard {
    tm: Arc<TrafficManager>,
    service_id: ServiceId,
    upstream_id: UpstreamId,
    started: Instant,
    finished: bool,
}

impl AdmissionGuard {
    pub fn new(tm: Arc<TrafficManager>, service_id: ServiceId, upstream_id: UpstreamId) -> Self {
        tm.on_request_start(&service_id, &upstream_id);

        Self {
            tm,
            service_id,
            upstream_id,
            started: Instant::now(),
            finished: false,
        }
    }

    pub fn success(&mut self) {
        self.finish(true);
    }

    pub fn failure(&mut self) {
        self.finish(false);
    }

    /// Ends the request without recording a success or a failure against
    /// the upstream. Use it when the attempt ended for a reason the upstream
    /// did not cause, such as a client that sent a bad request or went away,
    /// or a stale pooled connection that the proxy retries. A half-open
    /// circuit slot that the request held is returned.
    pub fn release(&mut self) {
        if self.finished {
            return;
        }

        self.tm
            .circuit_rollback(&self.service_id, &self.upstream_id);
        self.tm.on_request_end(&self.service_id, &self.upstream_id);

        self.finished = true;
    }

    fn finish(&mut self, success: bool) {
        if self.finished {
            return;
        }

        // Capture success/failure.
        if success {
            let latency = self.started.elapsed();
            self.tm
                .report_success(&self.service_id, &self.upstream_id, latency);
        } else {
            self.tm.report_failure(&self.service_id, &self.upstream_id);
        }

        self.tm
            .circuit_on_end(&self.service_id, &self.upstream_id, true, success);

        self.tm.on_request_end(&self.service_id, &self.upstream_id);

        self.finished = true;
    }
}

impl Drop for AdmissionGuard {
    fn drop(&mut self) {
        if !self.finished {
            // This covers a lot of potential faults...
            // - upstream crash
            // - canceled future
            // - panic
            // - early return
            tracing::warn!(
                service = %self.service_id,
                upstream = ?self.upstream_id,
                "request guard dropped without explicit completion"
            );
            self.finish(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AdmissionGuard;
    use crate::execution::traffic::snapshot::{ServiceSnapshot, TrafficSnapshot, UpstreamSnapshot};
    use crate::execution::traffic::{ServiceId, TrafficManager};
    use crate::runtime::{ResolvedAddr, UpstreamId, UpstreamRuntime, UpstreamTcpRuntime};
    use snakeway_conf::types::{HealthCheckConfig, LoadBalancingStrategy};
    use std::collections::HashMap;
    use std::sync::Arc;

    /// A manager with one upstream whose health check removes it after one
    /// failure, so a recorded failure is visible in the health status.
    fn manager_with_strict_health_check() -> (Arc<TrafficManager>, ServiceId, UpstreamId) {
        let service_id = ServiceId("test_svc".into());
        let upstream_id = UpstreamId::new(8080);
        let upstream_snapshot = UpstreamSnapshot {
            endpoint: UpstreamRuntime::Tcp(UpstreamTcpRuntime {
                id: upstream_id,
                host: "127.0.0.1".to_string(),
                port: 8080,
                resolved_addr: ResolvedAddr::new(([127, 0, 0, 1], 8080).into()),
                tls: None,
                weight: 1,
            }),
            weight: 1,
            metric_attributes: crate::execution::traffic::snapshot::upstream_metric_attributes(
                &service_id.0,
                upstream_id,
            ),
        };
        let mut services = HashMap::new();
        services.insert(
            service_id.clone(),
            ServiceSnapshot {
                service_id: service_id.clone(),
                strategy: LoadBalancingStrategy::RoundRobin,
                upstreams: vec![upstream_snapshot],
                circuit_breaker_cfg: Default::default(),
                health_check_cfg: HealthCheckConfig {
                    enable: true,
                    failure_threshold: 1,
                    unhealthy_cooldown_seconds: 60,
                },
                metric_service: crate::execution::traffic::snapshot::service_metric_attribute(
                    &service_id.0,
                ),
            },
        );
        let manager = Arc::new(TrafficManager::new(TrafficSnapshot { services }));
        (manager, service_id, upstream_id)
    }

    #[test]
    fn a_released_guard_ends_the_request_without_an_outcome() {
        // Arrange
        let (manager, service_id, upstream_id) = manager_with_strict_health_check();
        let mut guard = AdmissionGuard::new(manager.clone(), service_id.clone(), upstream_id);

        // Act
        guard.release();

        // Assert
        assert_eq!(manager.active_requests(&service_id, &upstream_id), 0);
        assert_eq!(manager.total_requests(&service_id, &upstream_id), 1);
        assert_eq!(manager.total_successes(&service_id, &upstream_id), 0);
        assert_eq!(manager.total_failures(&service_id, &upstream_id), 0);
        assert!(manager.health_status(&service_id, &upstream_id).healthy);
    }

    #[test]
    fn a_released_guard_records_nothing_when_dropped() {
        // Arrange
        let (manager, service_id, upstream_id) = manager_with_strict_health_check();
        let mut guard = AdmissionGuard::new(manager.clone(), service_id.clone(), upstream_id);
        guard.release();

        // Act
        drop(guard);

        // Assert
        assert_eq!(manager.active_requests(&service_id, &upstream_id), 0);
        assert_eq!(manager.total_failures(&service_id, &upstream_id), 0);
        assert!(manager.health_status(&service_id, &upstream_id).healthy);
    }

    #[test]
    fn a_failed_guard_marks_the_upstream_unhealthy() {
        // Arrange
        let (manager, service_id, upstream_id) = manager_with_strict_health_check();
        let mut guard = AdmissionGuard::new(manager.clone(), service_id.clone(), upstream_id);

        // Act
        guard.failure();

        // Assert
        assert_eq!(manager.active_requests(&service_id, &upstream_id), 0);
        assert_eq!(manager.total_failures(&service_id, &upstream_id), 1);
        assert!(!manager.health_status(&service_id, &upstream_id).healthy);
    }
}
