use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, Snapshot};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct PeripheralsCollector {
    lsusb_path: Option<String>,
    last_lsusb_check: Option<Instant>,
    cached_lsusb: Vec<String>,
}

impl PeripheralsCollector {
    pub fn new() -> Self {
        Self {
            lsusb_path: find_binary("lsusb").map(|p| p.to_string_lossy().into_owned()),
            last_lsusb_check: None,
            cached_lsusb: Vec::new(),
        }
    }
}

impl SystemCollector for PeripheralsCollector {
    fn name(&self) -> &'static str {
        "peripherals"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        if Path::new("/sys/bus/usb/devices").is_dir() {
            snap.peripherals.usb_devices = read_sysfs_usb_devices();
        } else if let Some(ref lsusb) = self.lsusb_path {
            let due = self
                .last_lsusb_check
                .map(|t| t.elapsed() >= Duration::from_secs(60))
                .unwrap_or(true);
            if due {
                self.last_lsusb_check = Some(Instant::now());
                if let Ok(out) = run_command_timeout(lsusb, &[], Duration::from_secs(2), 32 * 1024)
                {
                    if out.status_code == Some(0) {
                        self.cached_lsusb = parse_lsusb(&out.stdout);
                    }
                }
            }
            snap.peripherals.usb_devices.clone_from(&self.cached_lsusb);
        }

        snap.peripherals.bluetooth_status = detect_bluetooth();
        snap.peripherals.connected_displays = detect_connected_displays();
        snap.peripherals.cameras = detect_cameras();
        snap.peripherals.buses = detect_hw_buses();
        snap.peripherals.health = CollectorHealth::Healthy;
    }
}

fn read_sysfs_usb_devices() -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        // Skip root hubs (usb1, usb2...) and per-interface entries (1-1:1.0)
        if name_str.starts_with("usb") || name_str.contains(':') {
            continue;
        }
        let path = entry.path();
        let Ok(product) = fs::read_to_string(path.join("product")) else {
            continue;
        };
        let prod = product.trim();
        if prod.is_empty() {
            continue;
        }
        let label = match fs::read_to_string(path.join("manufacturer")) {
            Ok(m) if !m.trim().is_empty() => format!("{} {}", m.trim(), prod),
            _ => prod.to_string(),
        };
        devices.push(label);
    }
    devices.sort();
    devices.truncate(12);
    devices
}

pub fn parse_lsusb(stdout: &str) -> Vec<String> {
    let mut devices = Vec::new();
    for line in stdout.lines() {
        let Some((_, rest)) = line.split_once("ID ") else {
            continue;
        };
        let desc = rest.split_once(' ').map(|(_, d)| d.trim()).unwrap_or(rest);
        // Filter out internal root hubs to keep peripheral list compact and meaningful
        if desc.contains("root hub") {
            continue;
        }
        devices.push(desc.to_string());
    }
    devices.truncate(12);
    devices
}

fn detect_bluetooth() -> Option<String> {
    let Ok(entries) = fs::read_dir("/sys/class/bluetooth") else {
        return None;
    };
    let mut adapters = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("hci") && !name.contains(':') {
            adapters += 1;
        }
    }
    if adapters > 0 {
        Some(format!("{} adapter(s) present", adapters))
    } else {
        None
    }
}

fn detect_connected_displays() -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut displays = Vec::new();
    for entry in entries.flatten() {
        let status_p = entry.path().join("status");
        if let Ok(status) = fs::read_to_string(&status_p) {
            if status.trim() == "connected" {
                let name = entry.file_name().to_string_lossy().into_owned();
                let short = name
                    .split_once('-')
                    .map(|(_, r)| r.to_string())
                    .unwrap_or(name);
                displays.push(short);
            }
        }
    }
    displays.sort();
    displays.truncate(6);
    displays
}

fn detect_cameras() -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/class/video4linux") else {
        return Vec::new();
    };
    let mut cams = Vec::new();
    for entry in entries.flatten() {
        if let Ok(name) = fs::read_to_string(entry.path().join("name")) {
            let trimmed = name.trim();
            let lower = trimmed.to_lowercase();
            // Filter out SoC memory-to-memory codecs/ISP nodes (common on Raspberry Pi)
            if lower.contains("codec")
                || lower.contains("isp")
                || lower.contains("rpivid")
                || lower.contains("hevc")
            {
                continue;
            }
            if !trimmed.is_empty() && !cams.iter().any(|c| c == trimmed) {
                cams.push(trimmed.to_string());
            }
        }
    }
    cams.truncate(6);
    cams
}

fn detect_hw_buses() -> Vec<String> {
    let mut buses = Vec::new();
    if Path::new("/dev/gpiomem").exists() || Path::new("/dev/gpiochip0").exists() {
        buses.push("GPIO".to_string());
    }
    let i2c_count = count_dev_prefix("/dev", "i2c-");
    if i2c_count > 0 {
        buses.push(format!("I2C({})", i2c_count));
    }
    let spi_count = count_dev_prefix("/dev", "spidev");
    if spi_count > 0 {
        buses.push(format!("SPI({})", spi_count));
    }
    buses
}

fn count_dev_prefix(dir: &str, prefix: &str) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsusb_filtering_root_hubs() {
        let sample = "\
Bus 001 Device 001: ID 1d6b:0002 Linux Foundation 2.0 root hub
Bus 001 Device 002: ID 2109:3431 VIA Labs, Inc. Hub
Bus 002 Device 001: ID 1d6b:0003 Linux Foundation 3.0 root hub
";
        let devs = parse_lsusb(sample);
        assert_eq!(devs, vec!["VIA Labs, Inc. Hub".to_string()]);
    }
}
