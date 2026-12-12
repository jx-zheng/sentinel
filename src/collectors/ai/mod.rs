pub mod antigravity;
pub mod grok_build;

use crate::collectors::AiQuotaProvider;
use crate::config::Config;

pub fn default_providers(cfg: &Config) -> Vec<Box<dyn AiQuotaProvider>> {
    let mut list: Vec<Box<dyn AiQuotaProvider>> = Vec::new();
    if cfg.ai_providers.antigravity.enabled {
        list.push(Box::new(antigravity::AntigravityProvider::new()));
    }
    if cfg.ai_providers.grok_build.enabled {
        list.push(Box::new(grok_build::GrokBuildProvider::new()));
    }
    list
}
