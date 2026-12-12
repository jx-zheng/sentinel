use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::ServiceIntegration;
use crate::config::Config;
use crate::model::{CollectorHealth, ServiceStatus};
use std::path::Path;
use std::time::Duration;

pub struct DockerIntegration {
    bin_path: Option<String>,
}

impl DockerIntegration {
    pub fn new() -> Self {
        Self {
            bin_path: find_binary("docker").map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

impl ServiceIntegration for DockerIntegration {
    fn name(&self) -> &'static str {
        "Docker"
    }

    fn collect(&mut self, cfg: &Config) -> ServiceStatus {
        let Some(ref bin) = self.bin_path else {
            return ServiceStatus {
                name: "Docker".into(),
                detected: cfg.services.docker.enabled == Some(true),
                active: false,
                summary: "not installed".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable("docker not installed".into()),
            };
        };

        if !Path::new("/var/run/docker.sock").exists() {
            return ServiceStatus {
                name: "Docker".into(),
                detected: true,
                active: false,
                summary: "daemon socket absent".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable("docker socket missing".into()),
            };
        }

        match run_command_timeout(bin, &["ps", "-q"], Duration::from_secs(2), 16 * 1024) {
            Ok(out) if out.status_code == Some(0) => {
                let running = out.stdout.lines().filter(|l| !l.trim().is_empty()).count();
                ServiceStatus {
                    name: "Docker".into(),
                    detected: true,
                    active: true,
                    summary: format!("running · {} container(s)", running),
                    details: Vec::new(),
                    health: CollectorHealth::Healthy,
                }
            }
            Ok(out) => ServiceStatus {
                name: "Docker".into(),
                detected: true,
                active: false,
                summary: "daemon unavailable".into(),
                details: vec![out.stderr.lines().next().unwrap_or("").to_string()],
                health: CollectorHealth::Unavailable("docker ps failed".into()),
            },
            Err(e) => ServiceStatus {
                name: "Docker".into(),
                detected: true,
                active: false,
                summary: "timeout".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable(e),
            },
        }
    }
}
