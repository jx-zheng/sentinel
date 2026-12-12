pub mod docker;
pub mod pihole;
pub mod syncthing;
pub mod systemd;
pub mod tailscale;

use crate::collectors::ServiceIntegration;
use crate::config::Config;

pub fn default_integrations(cfg: &Config) -> Vec<Box<dyn ServiceIntegration>> {
    let mut list: Vec<Box<dyn ServiceIntegration>> = Vec::new();
    if cfg.services.tailscale.enabled != Some(false) {
        list.push(Box::new(tailscale::TailscaleIntegration::new()));
    }
    if cfg.services.pihole.enabled != Some(false) {
        list.push(Box::new(pihole::PiholeIntegration::new()));
    }
    if cfg.services.syncthing.enabled != Some(false) {
        list.push(Box::new(syncthing::SyncthingIntegration::new()));
    }
    if cfg.services.docker.enabled != Some(false) {
        list.push(Box::new(docker::DockerIntegration::new()));
    }
    list
}
