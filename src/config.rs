use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub intervals: IntervalsConfig,
    pub thresholds: ThresholdsConfig,
    pub panels: PanelsConfig,
    pub storage: StorageConfig,
    pub services: ServicesConfig,
    pub ai_providers: AiProvidersConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub render_interval_ms: u64,
    pub ascii_mode: bool,
    pub color_mode: ColorMode,
    pub theme: String,
    pub max_processes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Auto,
    Truecolor,
    #[serde(rename = "256")]
    Ansi256,
    Basic,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct IntervalsConfig {
    pub fast_secs: u64,
    pub medium_secs: u64,
    pub slow_secs: u64,
    pub ai_quota_secs: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ThresholdsConfig {
    pub cpu_warn: f32,
    pub cpu_crit: f32,
    pub mem_warn: f32,
    pub mem_crit: f32,
    pub temp_warn: f32,
    pub temp_crit: f32,
    pub disk_warn: f32,
    pub disk_crit: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PanelsConfig {
    pub system: bool,
    pub storage: bool,
    pub network: bool,
    pub access: bool,
    pub ai_quotas: bool,
    pub services: bool,
    pub peripherals: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct StorageConfig {
    pub include_mounts: Vec<String>,
    pub exclude_mounts: Vec<String>,
    pub exclude_fs_types: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ServicesConfig {
    pub auto_detect: bool,
    pub systemd_units: Vec<String>,
    pub tailscale: IntegrationToggleConfig,
    pub pihole: IntegrationToggleConfig,
    pub syncthing: SyncthingConfig,
    pub docker: IntegrationToggleConfig,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct IntegrationToggleConfig {
    /// `None` = auto-detect; `Some(true)` = force enable; `Some(false)` = disable.
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SyncthingConfig {
    pub enabled: Option<bool>,
    pub api_url: String,
    pub api_key_env: Option<String>,
    pub secret_file: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AiProvidersConfig {
    pub antigravity: AntigravityConfig,
    pub grok_build: GrokBuildConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AntigravityConfig {
    pub enabled: bool,
    pub command: Option<String>,
    pub timeout_secs: u64,
    pub interval_secs: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct GrokBuildConfig {
    pub enabled: bool,
    pub command: Option<String>,
    pub status_file: Option<String>,
    pub api_key_env: Option<String>,
    pub secret_file: Option<String>,
    pub timeout_secs: u64,
    pub interval_secs: u64,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            render_interval_ms: 2000,
            ascii_mode: false,
            color_mode: ColorMode::Auto,
            theme: "calm-dark".to_string(),
            max_processes: 16,
        }
    }
}

impl Default for IntervalsConfig {
    fn default() -> Self {
        Self {
            fast_secs: 2,
            medium_secs: 10,
            slow_secs: 15,
            ai_quota_secs: 300,
        }
    }
}

impl Default for ThresholdsConfig {
    fn default() -> Self {
        Self {
            cpu_warn: 70.0,
            cpu_crit: 90.0,
            mem_warn: 75.0,
            mem_crit: 90.0,
            temp_warn: 65.0,
            temp_crit: 80.0,
            disk_warn: 80.0,
            disk_crit: 92.0,
        }
    }
}

impl Default for PanelsConfig {
    fn default() -> Self {
        Self {
            system: true,
            storage: true,
            network: true,
            access: true,
            ai_quotas: true,
            services: true,
            peripherals: true,
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            include_mounts: Vec::new(),
            exclude_mounts: vec![
                "/snap".to_string(),
                "/run".to_string(),
                "/sys".to_string(),
                "/proc".to_string(),
                "/dev".to_string(),
            ],
            exclude_fs_types: vec![
                "tmpfs".to_string(),
                "devtmpfs".to_string(),
                "squashfs".to_string(),
                "proc".to_string(),
                "sysfs".to_string(),
                "cgroup2".to_string(),
                "cgroup".to_string(),
                "pstore".to_string(),
                "bpf".to_string(),
                "autofs".to_string(),
                "hugetlbfs".to_string(),
                "mqueue".to_string(),
                "debugfs".to_string(),
                "tracefs".to_string(),
                "fusectl".to_string(),
                "configfs".to_string(),
                "securityfs".to_string(),
                "binfmt_misc".to_string(),
                "devpts".to_string(),
                "overlay".to_string(),
            ],
        }
    }
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            auto_detect: true,
            systemd_units: vec!["ssh.service".to_string(), "tailscaled.service".to_string()],
            tailscale: IntegrationToggleConfig::default(),
            pihole: IntegrationToggleConfig::default(),
            syncthing: SyncthingConfig::default(),
            docker: IntegrationToggleConfig::default(),
        }
    }
}

impl Default for SyncthingConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            api_url: "http://127.0.0.1:8384".to_string(),
            api_key_env: Some("SYNCTHING_API_KEY".to_string()),
            secret_file: None,
        }
    }
}

impl Default for AntigravityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            command: None,
            timeout_secs: 15,
            interval_secs: 300,
        }
    }
}

impl Default for GrokBuildConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            command: None,
            status_file: None,
            api_key_env: Some("GROK_BUILD_API_KEY".to_string()),
            secret_file: None,
            timeout_secs: 10,
            interval_secs: 300,
        }
    }
}

/// Discover and load configuration from CLI path, XDG config, `~/.config/sentinel/config.toml`,
/// `./sentinel.toml`, or built-in defaults.
pub fn load_config(explicit_path: Option<&Path>) -> Result<(Config, Option<PathBuf>), String> {
    if let Some(p) = explicit_path {
        let content = fs::read_to_string(p)
            .map_err(|e| format!("failed to read config {}: {}", p.display(), e))?;
        let cfg: Config = toml::from_str(&content)
            .map_err(|e| format!("failed to parse config {}: {}", p.display(), e))?;
        return Ok((cfg, Some(p.to_path_buf())));
    }

    for candidate in default_config_candidates() {
        if candidate.is_file() {
            let content = fs::read_to_string(&candidate)
                .map_err(|e| format!("failed to read config {}: {}", candidate.display(), e))?;
            let cfg: Config = toml::from_str(&content)
                .map_err(|e| format!("failed to parse config {}: {}", candidate.display(), e))?;
            return Ok((cfg, Some(candidate)));
        }
    }

    Ok((Config::default(), None))
}

fn default_config_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            paths.push(PathBuf::from(xdg).join("sentinel").join("config.toml"));
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            paths.push(
                PathBuf::from(home)
                    .join(".config")
                    .join("sentinel")
                    .join("config.toml"),
            );
        }
    }
    paths.push(PathBuf::from("sentinel.toml"));
    paths
}

/// Safely load a secret from an environment variable or a restrictive-permission local file.
/// Rejects files readable by group/others (`mode & 0o077 != 0`) to prevent accidental exposure.
/// Never logs or returns the secret in error messages.
pub fn load_secret(
    env_var: Option<&str>,
    file_path: Option<&str>,
) -> Result<Option<String>, String> {
    if let Some(var) = env_var {
        if !var.is_empty() {
            if let Ok(val) = env::var(var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(Some(trimmed.to_string()));
                }
            }
        }
    }

    if let Some(path_str) = file_path {
        if !path_str.is_empty() {
            let expanded = expand_tilde(path_str);
            let meta = fs::metadata(&expanded)
                .map_err(|e| format!("secret file unavailable ({}): {}", expanded.display(), e))?;
            let mode = meta.permissions().mode();
            if mode & 0o077 != 0 {
                return Err(format!(
                    "secret file {} has overly permissive mode {:o}; require 0600",
                    expanded.display(),
                    mode & 0o777
                ));
            }
            let content = fs::read_to_string(&expanded)
                .map_err(|e| format!("failed reading secret file {}: {}", expanded.display(), e))?;
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return Ok(Some(trimmed.to_string()));
            }
        }
    }

    Ok(None)
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn default_config_roundtrip() {
        let cfg = Config::default();
        let toml_str = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: Config = toml::from_str(&toml_str).expect("deserialize");
        assert_eq!(parsed.intervals.fast_secs, 2);
        assert_eq!(parsed.intervals.ai_quota_secs, 300);
        assert_eq!(parsed.general.max_processes, 16);
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let raw = r#"
            [general]
            ascii_mode = true
            [thresholds]
            temp_warn = 60.0
        "#;
        let cfg: Config = toml::from_str(raw).expect("parse partial");
        assert!(cfg.general.ascii_mode);
        assert_eq!(cfg.thresholds.temp_warn, 60.0);
        assert_eq!(cfg.thresholds.temp_crit, 80.0);
        assert!(cfg.panels.ai_quotas);
    }

    #[test]
    fn load_secret_rejects_world_readable_file() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = env::temp_dir().join(format!("sentinel_secret_test_{}.txt", ts));
        fs::write(&tmp, "super-secret-value\n").unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).unwrap();

        let res = load_secret(None, Some(tmp.to_str().unwrap()));
        assert!(res.is_err());

        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).unwrap();
        let ok = load_secret(None, Some(tmp.to_str().unwrap())).unwrap();
        assert_eq!(ok.as_deref(), Some("super-secret-value"));
        let _ = fs::remove_file(&tmp);
    }
}
