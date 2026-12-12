use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::ServiceIntegration;
use crate::config::Config;
use crate::model::{CollectorHealth, ServiceStatus};
use std::time::Duration;

pub struct SyncthingIntegration {
    bin_path: Option<String>,
    systemctl_path: Option<String>,
}

impl SyncthingIntegration {
    pub fn new() -> Self {
        Self {
            bin_path: find_binary("syncthing").map(|p| p.to_string_lossy().into_owned()),
            systemctl_path: find_binary("systemctl").map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

impl ServiceIntegration for SyncthingIntegration {
    fn name(&self) -> &'static str {
        "Syncthing"
    }

    fn collect(&mut self, cfg: &Config) -> ServiceStatus {
        let Some(_) = self.bin_path else {
            return ServiceStatus {
                name: "Syncthing".into(),
                detected: cfg.services.syncthing.enabled == Some(true),
                active: false,
                summary: "not installed".into(),
                details: Vec::new(),
                health: CollectorHealth::Unavailable("syncthing not installed".into()),
            };
        };

        // Check systemd user/system service without exposing any API key.
        let mut active = false;
        if let Some(ref sc) = self.systemctl_path {
            if let Ok(out) =
                run_command_timeout(sc, &["is-active", "syncthing"], Duration::from_secs(1), 256)
            {
                if out.stdout.trim() == "active" {
                    active = true;
                }
            }
            if !active {
                if let Ok(out) = run_command_timeout(
                    sc,
                    &["--user", "is-active", "syncthing"],
                    Duration::from_secs(1),
                    256,
                ) {
                    if out.stdout.trim() == "active" {
                        active = true;
                    }
                }
            }
        }

        ServiceStatus {
            name: "Syncthing".into(),
            detected: true,
            active,
            summary: if active {
                "running".into()
            } else {
                "installed · inactive".into()
            },
            details: Vec::new(),
            health: CollectorHealth::Healthy,
        }
    }
}
