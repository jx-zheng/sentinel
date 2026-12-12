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

        // 1. Optional local JSON status file override (if configured and present)
        if let Some(ref file_path) = gb_cfg.status_file {
            let expanded = expand_tilde(file_path);
            if expanded.is_file() {
                match fs::read_to_string(&expanded) {
                    Ok(raw) => {
                        match parse_grok_status_file_json(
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
                let timeout = Duration::from_secs(gb_cfg.timeout_secs.max(5));
                match run_command_timeout(
                    &bin_path.to_string_lossy(),
                    &["usage", "--json"],
                    timeout,
                    64 * 1024,
                ) {
                    Ok(out) if out.status_code == Some(0) => {
                        match parse_grok_cli_json(
                            &out.stdout,
                            &format!("{} usage --json", cand),
                            gb_cfg.interval_secs,
                        ) {
                            Ok(q) => {
                                self.last_good = Some(q.clone());
                                return q;
                            }
                            Err(e) => return self.stale_or_unavailable(cfg, &e),
                        }
                    }
                    Ok(out) => {
                        return self.stale_or_unavailable(
                            cfg,
                            &format!("{} exited {:?}", cand, out.status_code),
                        );
                    }
                    Err(e) => return self.stale_or_unavailable(cfg, &e),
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
struct GrokStatusFilePayload {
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

/// Real schema returned by `grok usage --json` (plus forward-compatible optional pool fields).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrokCliUsagePayload {
    status: Option<String>,
    plan: Option<String>,
    period: Option<String>,
    used_percent: Option<f64>,
    auto_percent_used: Option<f64>,
    api_percent_used: Option<f64>,
    resets_at: Option<String>,
    pay_as_you_go: Option<GrokPayAsYouGo>,
    partial_failure: Option<String>,
}

#[derive(Deserialize)]
struct GrokPayAsYouGo {
    mode: Option<String>,
}

/// Parse the official `grok usage --json` CLI output strictly so CLI parse errors are never masked.
pub fn parse_grok_cli_json(
    json_str: &str,
    source: &str,
    interval_secs: u64,
) -> Result<AiProviderQuota, String> {
    let cli: GrokCliUsagePayload =
        serde_json::from_str(json_str).map_err(|e| format!("invalid grok cli json: {}", e))?;

    if let Some(ref st) = cli.status {
        if st != "ok" && st != "SUCCESS" {
            return Err(format!("grok usage status: {}", st));
        }
    }

    let window_name = cli.period.unwrap_or_else(|| "current".to_string());
    let reset_at = cli
        .resets_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let payg_suffix = cli
        .pay_as_you_go
        .and_then(|p| p.mode)
        .filter(|m| !m.is_empty() && m != "disabled")
        .map(|m| format!(" · payg:{}", m))
        .unwrap_or_default();

    let mut groups = Vec::new();
    if cli.auto_percent_used.is_some() || cli.api_percent_used.is_some() {
        if let Some(auto_used) = cli.auto_percent_used {
            let pct_rem = (100.0 - auto_used).clamp(0.0, 100.0);
            groups.push(AiModelGroup {
                name: format!("Grok / Auto models{}", payg_suffix),
                windows: vec![AiQuotaWindow {
                    window_name: window_name.clone(),
                    label: window_name.clone(),
                    used: None,
                    limit: None,
                    remaining: None,
                    unit: Some("%".to_string()),
                    pct_remaining: Some(pct_rem),
                    reset_at,
                }],
            });
        }
        if let Some(api_used) = cli.api_percent_used {
            let pct_rem = (100.0 - api_used).clamp(0.0, 100.0);
            groups.push(AiModelGroup {
                name: "Other-provider models".to_string(),
                windows: vec![AiQuotaWindow {
                    window_name: window_name.clone(),
                    label: window_name,
                    used: None,
                    limit: None,
                    remaining: None,
                    unit: Some("%".to_string()),
                    pct_remaining: Some(pct_rem),
                    reset_at,
                }],
            });
        }
    } else {
        let used_pct = cli
            .used_percent
            .ok_or_else(|| "missing usedPercent in grok usage output".to_string())?;
        let pct_remaining = (100.0 - used_pct).clamp(0.0, 100.0);
        let base_name = match cli.plan {
            Some(ref p) if !p.is_empty() => format!("Plan ({})", p),
            _ => "Grok Build".to_string(),
        };
        groups.push(AiModelGroup {
            name: format!("{}{}", base_name, payg_suffix),
            windows: vec![AiQuotaWindow {
                window_name: window_name.clone(),
                label: window_name,
                used: None,
                limit: None,
                remaining: None,
                unit: Some("%".to_string()),
                pct_remaining: Some(pct_remaining),
                reset_at,
            }],
        });
    }

    let health = match cli.partial_failure {
        Some(ref msg) if !msg.trim().is_empty() => {
            CollectorHealth::Stale(format!("partial: {}", msg.trim()))
        }
        _ => CollectorHealth::Healthy,
    };

    Ok(AiProviderQuota {
        provider: "Grok Build".into(),
        source: source.to_string(),
        health,
        last_updated: Some(Local::now()),
        stale_after_secs: interval_secs.max(60) * 2,
        groups,
    })
}

/// Parse Sentinel's optional `status_file` override JSON (`{ "groups": [...] }`).
pub fn parse_grok_status_file_json(
    json_str: &str,
    source: &str,
    interval_secs: u64,
) -> Result<AiProviderQuota, String> {
    let payload: GrokStatusFilePayload = serde_json::from_str(json_str)
        .map_err(|e| format!("invalid grok status_file json: {}", e))?;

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
        let mut cfg = Config::default();
        cfg.ai_providers.grok_build.command = Some("definitely-not-installed-grok-bin".to_string());
        let q = provider.collect(&cfg);
        assert_eq!(q.provider, "Grok Build");
        assert!(matches!(q.health, CollectorHealth::Unavailable(_)));
    }

    #[test]
    fn parses_real_grok_cli_weekly_and_monthly_json() {
        let weekly = r#"{
            "status": "ok",
            "plan": "Super",
            "period": "weekly",
            "usedPercent": 68.31,
            "resetsAt": "2026-12-08T01:56:22Z",
            "payAsYouGo": { "mode": "disabled" },
            "partialFailure": null
        }"#;
        let qw = parse_grok_cli_json(weekly, "grok usage --json", 300).unwrap();
        assert_eq!(qw.health, CollectorHealth::Healthy);
        assert_eq!(qw.groups[0].name, "Plan (Super)");
        assert_eq!(qw.groups[0].windows[0].window_name, "weekly");
        assert!((qw.groups[0].windows[0].pct_used().unwrap() - 68.31).abs() < 0.01);

        let monthly = r#"{
            "status": "ok",
            "plan": "Pro+",
            "period": "monthly",
            "usedPercent": 100.0,
            "resetsAt": "2027-01-05T06:01:20Z",
            "payAsYouGo": { "mode": "disabled" },
            "partialFailure": null
        }"#;
        let qm = parse_grok_cli_json(monthly, "grok usage --json", 300).unwrap();
        assert_eq!(qm.groups[0].name, "Plan (Pro+)");
        assert_eq!(qm.groups[0].windows[0].window_name, "monthly");
        assert_eq!(qm.groups[0].windows[0].pct_used(), Some(100.0));
    }

    #[test]
    fn rejects_non_ok_status_and_marks_partial_failure_stale() {
        let signed_out = r#"{"status": "signed_out"}"#;
        assert!(parse_grok_cli_json(signed_out, "grok usage --json", 300).is_err());

        let partial = r#"{
            "status": "ok",
            "plan": "Pro+",
            "period": "monthly",
            "usedPercent": 42.0,
            "partialFailure": "api pool unavailable"
        }"#;
        let qp = parse_grok_cli_json(partial, "grok usage --json", 300).unwrap();
        assert!(matches!(qp.health, CollectorHealth::Stale(_)));
        assert_eq!(qp.groups[0].windows[0].pct_used(), Some(42.0));
    }

    #[test]
    fn parses_forward_compatible_two_pool_cli_json() {
        let two_pool = r#"{
            "status": "ok",
            "plan": "Pro+",
            "period": "monthly",
            "autoPercentUsed": 25.0,
            "apiPercentUsed": 80.0
        }"#;
        let q = parse_grok_cli_json(two_pool, "grok usage --json", 300).unwrap();
        assert_eq!(q.groups.len(), 2);
        assert_eq!(q.groups[0].windows[0].pct_used(), Some(25.0));
        assert_eq!(q.groups[1].windows[0].pct_used(), Some(80.0));
    }

    #[test]
    fn parses_grok_status_file_override_json() {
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
        let q = parse_grok_status_file_json(raw, "status.json", 60).unwrap();
        assert_eq!(q.health, CollectorHealth::Healthy);
        assert_eq!(q.groups.len(), 2);
        assert_eq!(q.groups[0].windows[0].pct_remaining, Some(88.0));
        assert_eq!(q.groups[1].name, "Other-provider models");
    }
}
