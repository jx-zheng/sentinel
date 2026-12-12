use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::AiQuotaProvider;
use crate::config::Config;
use crate::model::{AiModelGroup, AiProviderQuota, AiQuotaWindow, CollectorHealth};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use std::time::Duration;

pub struct AntigravityProvider {
    last_good: Option<AiProviderQuota>,
}

impl AntigravityProvider {
    pub fn new() -> Self {
        Self { last_good: None }
    }

    fn stale_or_unavailable(&self, cfg: &Config, reason: String) -> AiProviderQuota {
        if let Some(mut prev) = self.last_good.clone() {
            prev.health = CollectorHealth::Stale(reason);
            prev.stale_after_secs = cfg.ai_providers.antigravity.interval_secs.max(60) * 2;
            return prev;
        }
        AiProviderQuota {
            provider: "Antigravity".into(),
            source: "agy usage --json".into(),
            health: CollectorHealth::Unavailable(format!("quota source unavailable ({})", reason)),
            last_updated: None,
            stale_after_secs: cfg.ai_providers.antigravity.interval_secs.max(60) * 2,
            groups: Vec::new(),
        }
    }
}

impl AiQuotaProvider for AntigravityProvider {
    fn name(&self) -> &'static str {
        "Antigravity"
    }

    fn interval_secs(&self, cfg: &Config) -> u64 {
        cfg.ai_providers.antigravity.interval_secs
    }

    fn collect(&mut self, cfg: &Config) -> AiProviderQuota {
        let bin_name = cfg
            .ai_providers
            .antigravity
            .command
            .as_deref()
            .unwrap_or("agy");
        let Some(bin_path) = find_binary(bin_name) else {
            return self.stale_or_unavailable(cfg, "agy CLI not found".into());
        };

        let timeout = Duration::from_secs(cfg.ai_providers.antigravity.timeout_secs.max(3));
        match run_command_timeout(
            &bin_path.to_string_lossy(),
            &["usage", "--json"],
            timeout,
            64 * 1024,
        ) {
            Ok(out) if out.status_code == Some(0) => {
                match parse_agy_usage_json(&out.stdout, cfg.ai_providers.antigravity.interval_secs)
                {
                    Ok(quota) => {
                        self.last_good = Some(quota.clone());
                        quota
                    }
                    Err(e) => self.stale_or_unavailable(cfg, e),
                }
            }
            Ok(out) => self.stale_or_unavailable(cfg, format!("agy exited {:?}", out.status_code)),
            Err(e) => self.stale_or_unavailable(cfg, e),
        }
    }
}

#[derive(Deserialize)]
struct AgyUsageResponse {
    status: Option<String>,
    command: Option<AgyCommand>,
}

#[derive(Deserialize)]
struct AgyCommand {
    data: Option<AgyData>,
}

#[derive(Deserialize)]
struct AgyData {
    groups: Option<Vec<AgyGroup>>,
}

#[derive(Deserialize)]
struct AgyGroup {
    name: String,
    buckets: Option<Vec<AgyBucket>>,
}

#[derive(Deserialize)]
struct AgyBucket {
    name: Option<String>,
    window: Option<String>,
    remaining_fraction: Option<f64>,
    reset_time: Option<String>,
}

pub fn parse_agy_usage_json(json_str: &str, interval_secs: u64) -> Result<AiProviderQuota, String> {
    let parsed: AgyUsageResponse =
        serde_json::from_str(json_str).map_err(|e| format!("invalid agy json: {}", e))?;

    if let Some(ref st) = parsed.status {
        if st != "SUCCESS" {
            return Err(format!("agy status {}", st));
        }
    }

    let raw_groups = parsed
        .command
        .and_then(|c| c.data)
        .and_then(|d| d.groups)
        .ok_or_else(|| "missing command.data.groups".to_string())?;

    let mut groups = Vec::with_capacity(raw_groups.len());
    for g in raw_groups {
        let mut windows = Vec::new();
        for b in g.buckets.unwrap_or_default() {
            let pct_rem = b.remaining_fraction.map(|f| (f * 100.0).clamp(0.0, 100.0));
            let reset_at = b
                .reset_time
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            let window_name = b.window.unwrap_or_else(|| "unknown".to_string());
            let label = b.name.unwrap_or_else(|| window_name.clone());
            windows.push(AiQuotaWindow {
                window_name,
                label,
                used: None,
                limit: None,
                remaining: None,
                unit: None,
                pct_remaining: pct_rem,
                reset_at,
            });
        }
        groups.push(AiModelGroup {
            name: g.name,
            windows,
        });
    }

    Ok(AiProviderQuota {
        provider: "Antigravity".into(),
        source: "agy usage --json".into(),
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
    fn parses_real_agy_usage_json() {
        let sample = r#"{
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.4815,
                                    "reset_time": "2026-12-18T06:10:39Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.9956,
                                    "reset_time": "2026-12-12T15:23:45Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 1
                                },
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let q = parse_agy_usage_json(sample, 60).unwrap();
        assert_eq!(q.provider, "Antigravity");
        assert_eq!(q.health, CollectorHealth::Healthy);
        assert_eq!(q.groups.len(), 2);
        assert_eq!(q.groups[0].name, "Gemini Models");
        assert_eq!(q.groups[0].windows[0].window_name, "weekly");
        assert!((q.groups[0].windows[0].pct_remaining.unwrap() - 48.15).abs() < 0.05);
        assert!(q.groups[0].windows[0].reset_at.is_some());
        assert_eq!(q.groups[1].name, "Claude and GPT models");
        assert_eq!(q.groups[1].windows[1].pct_remaining, Some(100.0));
        assert!(q.groups[1].windows[1].reset_at.is_none());
    }
}
