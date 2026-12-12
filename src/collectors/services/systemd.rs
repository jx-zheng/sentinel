use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::config::Config;
use std::path::Path;
use std::time::Duration;

/// Query failed systemd units and reboot-required state.
/// Also checks configured units in a single batched `systemctl is-active` call.
pub fn collect_systemd_summary(cfg: &Config) -> (Vec<String>, bool) {
    let reboot_required = Path::new("/var/run/reboot-required").exists();
    let Some(sc) = find_binary("systemctl") else {
        return (Vec::new(), reboot_required);
    };
    let sc_str = sc.to_string_lossy();

    let mut failed = Vec::new();
    if let Ok(out) = run_command_timeout(
        &sc_str,
        &["--failed", "--no-legend", "--no-pager"],
        Duration::from_secs(2),
        16 * 1024,
    ) {
        if out.status_code == Some(0) {
            for line in out.stdout.lines() {
                if let Some(unit) = line.split_whitespace().next() {
                    if !unit.is_empty() {
                        failed.push(unit.to_string());
                    }
                }
            }
        }
    }

    if !cfg.services.systemd_units.is_empty() {
        let args: Vec<&str> = std::iter::once("is-active")
            .chain(cfg.services.systemd_units.iter().map(|s| s.as_str()))
            .collect();
        if let Ok(out) = run_command_timeout(&sc_str, &args, Duration::from_secs(2), 4096) {
            for (unit, state) in cfg.services.systemd_units.iter().zip(out.stdout.lines()) {
                let st = state.trim();
                if st != "active" && st != "activating" && !failed.contains(unit) {
                    failed.push(format!("{} ({})", unit, st));
                }
            }
        }
    }

    failed.truncate(8);
    (failed, reboot_required)
}
