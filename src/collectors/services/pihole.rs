use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::ServiceIntegration;
use crate::config::Config;
use crate::model::{CollectorHealth, ServiceStatus};
use std::time::Duration;

pub struct PiholeIntegration {
    bin_path: Option<String>,
}

impl PiholeIntegration {
    pub fn new() -> Self {
        Self {
            bin_path: find_binary("pihole").map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

impl ServiceIntegration for PiholeIntegration {
    fn name(&self) -> &'static str {
        "Pi-hole"
    }

    fn collect(&mut self, cfg: &Config) -> ServiceStatus {
        let Some(ref bin) = self.bin_path else {
            return ServiceStatus {
                name: "Pi-hole".into(),
                detected: cfg.services.pihole.enabled == Some(true),
                active: false,
                summary: "not installed".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable("pihole not installed".into()),
            };
        };

        match run_command_timeout(bin, &["status"], Duration::from_secs(2), 8192) {
            Ok(out) => {
                let lower = out.stdout.to_lowercase();
                let blocking_enabled = lower.contains("blocking is enabled");
                let active = out.status_code == Some(0) && !lower.contains("not running");
                let summary = if blocking_enabled {
                    "running · blocking enabled".to_string()
                } else if active {
                    "running · blocking disabled".to_string()
                } else {
                    "stopped".to_string()
                };
                ServiceStatus {
                    name: "Pi-hole".into(),
                    detected: true,
                    active,
                    summary,
                    details: Vec::new(),
                    health: CollectorHealth::Healthy,
                }
            }
            Err(e) => ServiceStatus {
                name: "Pi-hole".into(),
                detected: true,
                active: false,
                summary: "unavailable".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable(e),
            },
        }
    }
}
