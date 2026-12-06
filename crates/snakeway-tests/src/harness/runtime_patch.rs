use crate::constants::{CERT_PEBBLE_CA_PEM, TEST_HOST};
use crate::harness::acme::acme_test_root;
use snakeway::testing_api::conf::types::RuntimeConfig;
use url::Url;

use snakeway::testing_api::conf::types::RouteConfig;
use std::path::PathBuf;

pub fn patch_runtime(cfg: &mut RuntimeConfig, listener_ports: &[u16], upstream_ports: &[u16]) {
    patch_listener_ports(cfg, listener_ports);
    patch_upstream_ports(cfg, upstream_ports);
    patch_paths(cfg);
    patch_acme_paths(cfg);
}

/// Patches listener addresses and fixture paths without touching upstream
/// endpoints. For servers built against upstreams the test already bound.
pub fn patch_listener_ports_only(cfg: &mut RuntimeConfig, listener_ports: &[u16]) {
    patch_listener_ports(cfg, listener_ports);
    patch_paths(cfg);
}

pub fn patch_paths(cfg: &mut RuntimeConfig) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures_root = manifest_dir.join("fixtures/public");
    for route_cfg in &mut cfg.routes {
        if let RouteConfig::Static(route) = route_cfg {
            route.file_dir = fixtures_root.clone();
        }
    }
}

fn patch_listener_ports(cfg: &mut RuntimeConfig, listener_ports: &[u16]) {
    // Redirect listeners use fixed ports (e.g. 5002 for Pebble HTTP-01 challenges)
    // and must not be reassigned.
    let non_redirect_count = cfg
        .listeners
        .iter()
        .filter(|l| l.redirect.is_none())
        .count();
    assert_eq!(
        listener_ports.len(),
        non_redirect_count,
        "invalid number of ports allocated for listeners {} {}",
        listener_ports.len(),
        non_redirect_count
    );

    // Patch only non-redirect listener addresses. A redirect listener points
    // at the listener it upgrades to, so its destination follows the move.
    let mut port_iter = listener_ports.iter();
    let mut moved = Vec::new();
    for listener in cfg.listeners.iter_mut() {
        if listener.redirect.is_some() {
            continue;
        }
        if let Some(port) = port_iter.next() {
            let old_port = listener.addr.rsplit_once(':').map(|(_, p)| p.to_string());
            moved.extend(old_port.map(|old_port| (old_port, *port)));
            listener.addr = format!("{TEST_HOST}:{port}");
        }
    }
    for redirect in cfg.listeners.iter_mut().filter_map(|l| l.redirect.as_mut()) {
        let Some((host, old_port)) = redirect.destination.rsplit_once(':') else {
            continue;
        };
        if let Some((_, new_port)) = moved.iter().find(|(port, _)| port == old_port) {
            redirect.destination = format!("{host}:{new_port}");
        }
    }
}

fn patch_acme_paths(cfg: &mut RuntimeConfig) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Some(tls_auto) = cfg.server.tls_automation.as_mut() else {
        return;
    };
    // Point the ACME data dir at the per-process temp root so state stays fresh
    // across runs and is found regardless of cwd.
    tls_auto.acme.data_dir = acme_test_root().join("orders");
    // Absolutize the Pebble CA file path.
    if tls_auto.acme.ca_file.is_some() {
        tls_auto.acme.ca_file = Some(manifest_dir.join(CERT_PEBBLE_CA_PEM));
    }
}

fn patch_upstream_ports(cfg: &mut RuntimeConfig, upstream_ports: &[u16]) {
    if upstream_ports.is_empty() {
        return;
    }
    assert!(
        !cfg.services.is_empty(),
        "no services to patch upstream ports into"
    );

    // Patch upstream URLs (preserve scheme). Every service maps its upstreams
    // onto the same allocated ports, in declaration order.
    for svc in cfg.services.values_mut() {
        let tcp_upstreams: Vec<_> = svc.tcp_upstreams_mut().collect();
        assert!(
            tcp_upstreams.len() <= upstream_ports.len(),
            "fixture defines {} upstreams but only {} ports allocated",
            tcp_upstreams.len(),
            upstream_ports.len()
        );

        for (i, up) in tcp_upstreams.into_iter().enumerate() {
            let mut url = Url::parse(&up.url).expect("invalid upstream URL in fixture");

            url.set_port(Some(upstream_ports[i]))
                .expect("failed to set upstream port");

            up.url = url.to_string();
        }
    }
}
