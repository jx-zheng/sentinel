use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::ServiceIntegration;
use crate::config::Config;
use crate::model::{CollectorHealth, ServiceStatus};
use serde::Deserialize;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const TAILSCALED_SOCK: &str = "/run/tailscale/tailscaled.sock";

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
        // Prefer Tailscale LocalAPI over Unix socket (zero subprocess overhead).
        if Path::new(TAILSCALED_SOCK).exists() {
            if let Ok(json_body) = query_tailscale_socket(TAILSCALED_SOCK) {
                if let Ok(st) = parse_tailscale_status(&json_body) {
                    return st;
                }
            }
        }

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

fn query_tailscale_socket(sock_path: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(sock_path).map_err(|e| e.to_string())?;
    let timeout = Some(Duration::from_secs(2));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    stream
        .write_all(b"GET /localapi/v0/status HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n")
        .map_err(|e| e.to_string())?;

    let mut raw = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let max_bytes = 256 * 1024;
    while raw.len() < max_bytes {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(max_bytes - raw.len());
                raw.extend_from_slice(&chunk[..take]);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    strip_http_headers(&text).map(str::to_string)
}

pub fn strip_http_headers(http_resp: &str) -> Result<&str, String> {
    if let Some((_, body)) = http_resp.split_once("\r\n\r\n") {
        Ok(body)
    } else if let Some((_, body)) = http_resp.split_once("\n\n") {
        Ok(body)
    } else {
        Err("malformed HTTP response from tailscaled socket".to_string())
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
    #[serde(rename = "HostName")]
    host_name: Option<String>,
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<String>>,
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

    if let Some(ref peers) = parsed.peer {
        if peers.len() <= 3 {
            let mut peer_rows: Vec<(bool, String, Option<String>)> = peers
                .values()
                .map(|p| {
                    let is_online = p.online == Some(true);
                    let short_name = p
                        .dns_name
                        .as_deref()
                        .and_then(|d| d.split('.').next())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| p.host_name.clone())
                        .unwrap_or_else(|| "peer".to_string());
                    let ipv4 = p
                        .tailscale_ips
                        .as_ref()
                        .and_then(|ips| ips.iter().find(|ip| ip.contains('.')))
                        .cloned();
                    (is_online, short_name, ipv4)
                })
                .collect();
            peer_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            for (is_online, name, ipv4) in peer_rows {
                let icon = if is_online { "●" } else { "○" };
                let ip_part = ipv4.map(|i| format!(" ({})", i)).unwrap_or_default();
                let off_part = if is_online { "" } else { " [off]" };
                details.push(format!("{} {}{}{}", icon, name, ip_part, off_part));
            }
        }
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
            "TailscaleIPs": ["100.64.0.10", "fd7a::1"],
            "Self": {
                "HostName": "node",
                "DNSName": "node.tailnet.ts.net.",
                "ExitNode": false,
                "ExitNodeOption": false,
                "AllowedIPs": ["100.64.0.10/32"]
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
        assert_eq!(st.details[0], "node.tailnet.ts.net (100.64.0.10)");
        assert_eq!(st.details.len(), 3);
    }

    #[test]
    fn lists_peers_when_three_or_fewer_and_omits_when_four_or_more() {
        let three = r#"{
            "BackendState": "Running",
            "TailscaleIPs": ["100.64.0.10"],
            "Self": { "HostName": "node", "DNSName": "node.tailnet.ts.net." },
            "Peer": {
                "p1": { "HostName": "phone", "DNSName": "phone.tailnet.ts.net.", "TailscaleIPs": ["100.64.0.11"], "Online": false },
                "p2": { "HostName": "laptop", "DNSName": "laptop.tailnet.ts.net.", "TailscaleIPs": ["100.64.0.12"], "Online": true }
            }
        }"#;
        let st3 = parse_tailscale_status(three).unwrap();
        assert_eq!(st3.details[1], "● laptop (100.64.0.12)");
        assert_eq!(st3.details[2], "○ phone (100.64.0.11) [off]");

        let four = r#"{
            "BackendState": "Running",
            "TailscaleIPs": ["100.64.0.10"],
            "Self": { "HostName": "node", "DNSName": "node.tailnet.ts.net." },
            "Peer": {
                "p1": { "HostName": "a", "Online": true },
                "p2": { "HostName": "b", "Online": true },
                "p3": { "HostName": "c", "Online": false },
                "p4": { "HostName": "d", "Online": false }
            }
        }"#;
        let st4 = parse_tailscale_status(four).unwrap();
        assert!(st4.summary.contains("2/4 peers"));
        assert_eq!(st4.details.len(), 1);
    }

    #[test]
    fn strips_http_headers_from_localapi_response() {
        let raw_http = "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"BackendState\":\"Running\"}";
        let body = strip_http_headers(raw_http).unwrap();
        let st = parse_tailscale_status(body).unwrap();
        assert!(st.active);
    }
}
