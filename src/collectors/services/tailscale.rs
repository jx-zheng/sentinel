use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::ServiceIntegration;
use crate::config::Config;
use crate::model::{CollectorHealth, ServiceStatus};
use serde::Deserialize;
use std::time::Duration;

pub struct TailscaleIntegration {
    bin_path: Option<String>,
}

impl TailscaleIntegration {
    pub fn new() -> Self {
        Self {
            bin_path: find_binary("tailscale").map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

impl ServiceIntegration for TailscaleIntegration {
    fn name(&self) -> &'static str {
        "Tailscale"
    }

    fn collect(&mut self, cfg: &Config) -> ServiceStatus {
        let Some(ref bin) = self.bin_path else {
            return ServiceStatus {
                name: "Tailscale".into(),
                detected: cfg.services.tailscale.enabled == Some(true),
                active: false,
                summary: "not installed".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable("tailscale binary not found".into()),
            };
        };

        match run_command_timeout(
            bin,
            &["status", "--json"],
            Duration::from_secs(3),
            256 * 1024,
        ) {
            Ok(out) if out.status_code == Some(0) => match parse_tailscale_status(&out.stdout) {
                Ok(st) => st,
                Err(e) => ServiceStatus {
                    name: "Tailscale".into(),
                    detected: true,
                    active: false,
                    summary: "parse error".into(),
                    details: Vec::new(),
                    health: CollectorHealth::Unavailable(e),
                },
            },
            Ok(out) => ServiceStatus {
                name: "Tailscale".into(),
                detected: true,
                active: false,
                summary: "stopped".into(),
                details: vec![out
                    .stderr
                    .lines()
                    .next()
                    .unwrap_or("not running")
                    .to_string()],
                health: CollectorHealth::Unavailable("tailscale not running".into()),
            },
            Err(e) => ServiceStatus {
                name: "Tailscale".into(),
                detected: true,
                active: false,
                summary: "error".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable(e),
            },
        }
    }
}

#[derive(Deserialize)]
struct TsStatus {
    #[serde(rename = "BackendState")]
    backend_state: Option<String>,
    #[serde(rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<String>>,
    #[serde(rename = "Self")]
    self_node: Option<TsNode>,
    #[serde(rename = "Peer")]
    peer: Option<std::collections::HashMap<String, TsPeer>>,
    #[serde(rename = "ExitNodeStatus")]
    exit_node_status: Option<TsExitNodeStatus>,
}

#[derive(Deserialize)]
struct TsNode {
    #[serde(rename = "HostName")]
    host_name: Option<String>,
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(rename = "ExitNode")]
    exit_node: Option<bool>,
    #[serde(rename = "ExitNodeOption")]
    exit_node_option: Option<bool>,
    #[serde(rename = "AllowedIPs")]
    allowed_ips: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct TsPeer {
    #[serde(rename = "Online")]
    online: Option<bool>,
}

#[derive(Deserialize)]
struct TsExitNodeStatus {
    #[serde(rename = "Online")]
    online: Option<bool>,
}

pub fn parse_tailscale_status(json_str: &str) -> Result<ServiceStatus, String> {
    let parsed: TsStatus =
        serde_json::from_str(json_str).map_err(|e| format!("tailscale json: {}", e))?;

    let state = parsed
        .backend_state
        .unwrap_or_else(|| "Unknown".to_string());
    let active = state == "Running";

    let ip = parsed
        .tailscale_ips
        .as_ref()
        .and_then(|ips| ips.iter().find(|ip| ip.contains('.')))
        .cloned();

    let host = parsed
        .self_node
        .as_ref()
        .and_then(|s| s.dns_name.clone().or_else(|| s.host_name.clone()))
        .map(|s| s.trim_end_matches('.').to_string());

    let (online_peers, total_peers) = match parsed.peer {
        Some(ref peers) => {
            let total = peers.len();
            let online = peers.values().filter(|p| p.online == Some(true)).count();
            (online, total)
        }
        None => (0, 0),
    };

    let mut details = Vec::new();
    if let (Some(h), Some(i)) = (host.as_deref(), ip.as_deref()) {
        details.push(format!("{} ({})", h, i));
    } else if let Some(i) = ip {
        details.push(i);
    }

    let mut exit_info = String::new();
    if let Some(ref en) = parsed.exit_node_status {
        exit_info = if en.online == Some(true) {
            "exit:using".to_string()
        } else {
            "exit:offline".to_string()
        };
    } else if let Some(ref self_n) = parsed.self_node {
        if self_n.exit_node_option == Some(true) || self_n.exit_node == Some(true) {
            exit_info = "exit-node:advertised".to_string();
        }
        if let Some(ref routes) = self_n.allowed_ips {
            let extra_routes: Vec<&str> = routes
                .iter()
                .map(|r| r.as_str())
                .filter(|r| !r.ends_with("/32") && !r.ends_with("/128"))
                .collect();
            if !extra_routes.is_empty() {
                details.push(format!("routes: {}", extra_routes.join(",")));
            }
        }
    }

    let summary = if exit_info.is_empty() {
        format!(
            "{} · {}/{} peers",
            state.to_lowercase(),
            online_peers,
            total_peers
        )
    } else {
        format!(
            "{} · {}/{} peers · {}",
            state.to_lowercase(),
            online_peers,
            total_peers,
            exit_info
        )
    };

    Ok(ServiceStatus {
        name: "Tailscale".into(),
        detected: true,
        active,
        summary,
        details,
        health: CollectorHealth::Healthy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tailscale_json_snapshot() {
        let raw = r#"{
            "BackendState": "Running",
            "TailscaleIPs": ["100.91.22.84", "fd7a::1"],
            "Self": {
                "HostName": "rpi",
                "DNSName": "rpi.taila718b6.ts.net.",
                "ExitNode": false,
                "ExitNodeOption": false,
                "AllowedIPs": ["100.91.22.84/32"]
            },
            "Peer": {
                "p1": { "Online": true },
                "p2": { "Online": false }
            }
        }"#;
        let st = parse_tailscale_status(raw).unwrap();
        assert!(st.detected);
        assert!(st.active);
        assert!(st.summary.contains("1/2 peers"));
        assert_eq!(st.details[0], "rpi.taila718b6.ts.net (100.91.22.84)");
    }
}
