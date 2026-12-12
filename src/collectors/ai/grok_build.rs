use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::AiQuotaProvider;
use crate::config::{expand_tilde, load_secret, Config};
use crate::model::{AiModelGroup, AiProviderQuota, AiQuotaWindow, CollectorHealth};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use std::fs;
use std::time::Duration;

pub struct GrokBuildProvider {
    last_good: Option<AiProviderQuota>,
}

impl GrokBuildProvider {
    pub fn new() -> Self {
        Self { last_good: None }
    }

    fn stale_or_unavailable(&self, cfg: &Config, reason: &str) -> AiProviderQuota {
        if let Some(mut prev) = self.last_good.clone() {
            prev.health = CollectorHealth::Stale(reason.to_string());
            prev.stale_after_secs = cfg.ai_providers.grok_build.interval_secs.max(60) * 2;
            return prev;
        }
        AiProviderQuota {
            provider: "Grok Build".into(),
            source: "unconfigured".into(),
            health: CollectorHealth::Unavailable("quota source unavailable".into()),
            last_updated: None,
            stale_after_secs: cfg.ai_providers.grok_build.interval_secs.max(60) * 2,
            groups: Vec::new(),
        }
    }
}

impl AiQuotaProvider for GrokBuildProvider {
    fn name(&self) -> &'static str {
        "Grok Build"
    }

    fn interval_secs(&self, cfg: &Config) -> u64 {
        cfg.ai_providers.grok_build.interval_secs
    }

    fn collect(&mut self, cfg: &Config) -> AiProviderQuota {
        let gb_cfg = &cfg.ai_providers.grok_build;

        // 1. Optional local JSON status file (if configured and present)
        if let Some(ref file_path) = gb_cfg.status_file {
            let expanded = expand_tilde(file_path);
            if expanded.is_file() {
                match fs::read_to_string(&expanded) {
                    Ok(raw) => {
                        match parse_grok_build_json(
                            &raw,
                            &expanded.display().to_string(),
                            gb_cfg.interval_secs,
                        ) {
                            Ok(q) => {
                                self.last_good = Some(q.clone());
                                return q;
                            }
                            Err(e) => return self.stale_or_unavailable(cfg, &e),
                        }
                    }
                    Err(e) => return self.stale_or_unavailable(cfg, &e.to_string()),
                }
            }
        }

        // 2. Local CLI if configured or installed (`grok-build` / `grok`)
        let candidates: Vec<&str> = if let Some(ref cmd) = gb_cfg.command {
            vec![cmd.as_str()]
        } else {
            vec!["grok-build", "grok"]
        };

        for cand in candidates {
            if let Some(bin_path) = find_binary(cand) {
                let timeout = Duration::from_secs(gb_cfg.timeout_secs.max(3));
                if let Ok(out) = run_command_timeout(
                    &bin_path.to_string_lossy(),
                    &["usage", "--json"],
                    timeout,
                    64 * 1024,
                ) {
                    if out.status_code == Some(0) {
                        if let Ok(q) = parse_grok_build_json(
                            &out.stdout,
                            &format!("{} usage --json", cand),
                            gb_cfg.interval_secs,
                        ) {
                            self.last_good = Some(q.clone());
                            return q;
                        }
                    }
                }
            }
        }

        // 3. Validate secret availability without ever logging/exposing it;
        //    if no local CLI or status file exists, report quota source unavailable.
        let _ = load_secret(gb_cfg.api_key_env.as_deref(), gb_cfg.secret_file.as_deref());
        self.stale_or_unavailable(cfg, "quota source unavailable")
    }
}

#[derive(Deserialize)]
struct GrokUsagePayload {
    groups: Vec<GrokGroup>,
}

#[derive(Deserialize)]
struct GrokGroup {
    name: String,
    windows: Vec<GrokWindow>,
}

#[derive(Deserialize)]
struct GrokWindow {
    window_name: String,
    label: Option<String>,
    used: Option<f64>,
    limit: Option<f64>,
    remaining: Option<f64>,
    unit: Option<String>,
    pct_remaining: Option<f64>,
    reset_at: Option<String>,
}

pub fn parse_grok_build_json(
    json_str: &str,
    source: &str,
    interval_secs: u64,
) -> Result<AiProviderQuota, String> {
    let payload: GrokUsagePayload =
        serde_json::from_str(json_str).map_err(|e| format!("invalid grok build json: {}", e))?;

    let mut groups = Vec::with_capacity(payload.groups.len());
    for g in payload.groups {
        let mut windows = Vec::with_capacity(g.windows.len());
        for w in g.windows {
            let pct_remaining = w.pct_remaining.or_else(|| match (w.remaining, w.limit) {
                (Some(rem), Some(lim)) if lim > 0.0 => Some((rem / lim * 100.0).clamp(0.0, 100.0)),
                _ => None,
            });
            let reset_at = w
                .reset_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));

            windows.push(AiQuotaWindow {
                label: w.label.unwrap_or_else(|| w.window_name.clone()),
                window_name: w.window_name,
                used: w.used,
                limit: w.limit,
                remaining: w.remaining,
                unit: w.unit,
                pct_remaining,
                reset_at,
            });
        }
        groups.push(AiModelGroup {
            name: g.name,
            windows,
        });
    }

    Ok(AiProviderQuota {
        provider: "Grok Build".into(),
        source: source.to_string(),
        health: CollectorHealth::Healthy,
        last_updated: Some(Local::now()),
        stale_after_secs: interval_secs.max(60) * 2,
        groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grok_build_unavailable_when_not_installed() {
        let mut provider = GrokBuildProvider::new();
        let cfg = Config::default();
        let q = provider.collect(&cfg);
        assert_eq!(q.provider, "Grok Build");
        assert!(matches!(q.health, CollectorHealth::Unavailable(_)));
    }

    #[test]
    fn parses_grok_build_normalized_json() {
        let raw = r#"{
            "groups": [
                {
                    "name": "Grok models",
                    "windows": [
                        {
                            "window_name": "current",
                            "used": 12.0,
                            "limit": 100.0,
                            "remaining": 88.0,
                            "unit": "req",
                            "reset_at": "2026-12-12T16:00:00Z"
                        }
                    ]
                },
                {
                    "name": "Other-provider models",
                    "windows": [
                        {
                            "window_name": "current",
                            "pct_remaining": 75.0
                        }
                    ]
                }
            ]
        }"#;
        let q = parse_grok_build_json(raw, "status.json", 60).unwrap();
        assert_eq!(q.health, CollectorHealth::Healthy);
        assert_eq!(q.groups.len(), 2);
        assert_eq!(q.groups[0].windows[0].pct_remaining, Some(88.0));
        assert_eq!(q.groups[1].name, "Other-provider models");
    }
}
