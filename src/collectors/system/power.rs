use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::model::{PowerSnapshot, Snapshot};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct PowerSupplyReading {
    ac_online: Option<bool>,
    battery_pct: Option<u8>,
    battery_status: Option<String>,
    bat_watts: Option<f32>,
}

struct BatteryEntry {
    status: Option<String>,
    capacity: Option<u8>,
    energy_now: Option<u64>,
    energy_full: Option<u64>,
    watts: Option<f32>,
}

pub struct PowerCollector {
    rapl_energy_path: Option<PathBuf>,
    rapl_max_range_uj: Option<u64>,
    prev_rapl: Option<(u64, Instant)>,
    hwmon_power_path: Option<PathBuf>,
    vcgencmd_path: Option<String>,
    pmic_supported: bool,
    last_pmic_check: Option<Instant>,
    cached_pmic_watts: Option<f32>,
}

impl PowerCollector {
    pub fn new() -> Self {
        let (rapl_energy_path, rapl_max_range_uj) = find_rapl_package();
        let hwmon_power_path = find_hwmon_power_path();
        let vcgencmd_path = if Path::new("/dev/vcio").exists() {
            find_binary("vcgencmd").map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        };
        let pmic_supported = vcgencmd_path.is_some();

        Self {
            rapl_energy_path,
            rapl_max_range_uj,
            prev_rapl: None,
            hwmon_power_path,
            vcgencmd_path,
            pmic_supported,
            last_pmic_check: None,
            cached_pmic_watts: None,
        }
    }

    fn read_rapl_watts(&mut self) -> Option<f32> {
        let path = self.rapl_energy_path.as_ref()?;
        let cur_uj = read_u64(path)?;
        let now = Instant::now();
        let watts = if let Some((prev_uj, prev_time)) = self.prev_rapl {
            let elapsed = now.duration_since(prev_time).as_secs_f64();
            calc_rapl_watts(prev_uj, cur_uj, self.rapl_max_range_uj, elapsed)
        } else {
            None
        };
        self.prev_rapl = Some((cur_uj, now));
        watts
    }

    fn read_hwmon_watts(&self) -> Option<f32> {
        let path = self.hwmon_power_path.as_ref()?;
        let uw = read_i64(path)?;
        let w = (uw.abs() as f64 / 1_000_000.0) as f32;
        (w > 0.0).then_some(w)
    }

    fn read_pmic_watts(&mut self) -> Option<f32> {
        if !self.pmic_supported {
            return None;
        }
        let vcg = self.vcgencmd_path.as_deref()?;
        let due = self
            .last_pmic_check
            .map(|t| t.elapsed() >= Duration::from_secs(3))
            .unwrap_or(true);
        if due {
            self.last_pmic_check = Some(Instant::now());
            match run_command_timeout(vcg, &["pmic_read_adc"], Duration::from_secs(1), 4096) {
                Ok(out) if out.status_code == Some(0) => {
                    if let Some(w) = parse_pmic_read_adc(&out.stdout) {
                        self.cached_pmic_watts = Some(w);
                    } else {
                        self.pmic_supported = false;
                        self.cached_pmic_watts = None;
                    }
                }
                _ => {
                    self.pmic_supported = false;
                    self.cached_pmic_watts = None;
                }
            }
        }
        self.cached_pmic_watts
    }
}

impl SystemCollector for PowerCollector {
    fn name(&self) -> &'static str {
        "power"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        let ps = collect_power_supply(Path::new("/sys/class/power_supply"));
        // Sample RAPL every tick so the delta window stays up to date if needed.
        let rapl_watts = self.read_rapl_watts();

        let bat_active = matches!(
            ps.battery_status.as_deref(),
            Some("Charging") | Some("Discharging")
        );
        let active_bat_watts = if bat_active {
            ps.bat_watts.filter(|&w| w > 0.0)
        } else {
            None
        };

        let (power_watts, power_source) = if let Some(w) = active_bat_watts {
            (Some(w), Some("battery".to_string()))
        } else if let Some(w) = rapl_watts {
            (Some(w), Some("RAPL pkg".to_string()))
        } else if let Some(w) = self.read_hwmon_watts() {
            (Some(w), Some("hwmon".to_string()))
        } else if let Some(w) = self.read_pmic_watts() {
            (Some(w), Some("PMIC".to_string()))
        } else {
            (None, None)
        };

        snap.power = PowerSnapshot {
            power_watts,
            power_source,
            battery_pct: ps.battery_pct,
            battery_status: ps.battery_status,
            ac_online: ps.ac_online,
        };
    }
}

#[cfg(test)]
fn select_power_reading(
    active_bat_watts: Option<f32>,
    rapl_watts: Option<f32>,
    hwmon_watts: Option<f32>,
    pmic_watts: Option<f32>,
) -> (Option<f32>, Option<String>) {
    if let Some(w) = active_bat_watts {
        (Some(w), Some("battery".to_string()))
    } else if let Some(w) = rapl_watts {
        (Some(w), Some("RAPL pkg".to_string()))
    } else if let Some(w) = hwmon_watts {
        (Some(w), Some("hwmon".to_string()))
    } else if let Some(w) = pmic_watts {
        (Some(w), Some("PMIC".to_string()))
    } else {
        (None, None)
    }
}

fn find_rapl_package() -> (Option<PathBuf>, Option<u64>) {
    let Ok(entries) = fs::read_dir("/sys/class/powercap") else {
        return (None, None);
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let name_str = fname.to_string_lossy();
        if !name_str.starts_with("intel-rapl:") && !name_str.starts_with("amd-rapl") {
            continue;
        }
        let dir = entry.path();
        let domain_name = read_trimmed(&dir.join("name")).unwrap_or_default();
        if domain_name != "package-0" {
            continue;
        }
        let energy_path = dir.join("energy_uj");
        if read_u64(&energy_path).is_some() {
            let max_range = read_u64(&dir.join("max_energy_range_uj"));
            return (Some(energy_path), max_range);
        }
    }
    (None, None)
}

fn find_hwmon_power_path() -> Option<PathBuf> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = read_trimmed(&dir.join("name")).unwrap_or_default();
        if name.starts_with("BAT") || name == "AC" {
            continue;
        }
        for file in &["power1_input", "power1_average"] {
            let p = dir.join(file);
            if read_i64(&p).is_some() {
                return Some(p);
            }
        }
    }
    None
}

fn collect_power_supply(base: &Path) -> PowerSupplyReading {
    let mut out = PowerSupplyReading::default();
    let Ok(entries) = fs::read_dir(base) else {
        return out;
    };

    let mut batteries: Vec<BatteryEntry> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(ps_type) = read_trimmed(&dir.join("type")) else {
            continue;
        };

        if ps_type == "Mains" || ps_type == "USB" || ps_type == "USB_PD" {
            if let Some(online) = read_trimmed(&dir.join("online")) {
                if online == "1" {
                    out.ac_online = Some(true);
                } else if online == "0" && out.ac_online.is_none() {
                    out.ac_online = Some(false);
                }
            }
            continue;
        }

        if ps_type != "Battery" {
            continue;
        }

        if read_trimmed(&dir.join("scope")).as_deref() == Some("Device") {
            continue;
        }
        if read_trimmed(&dir.join("present")).as_deref() == Some("0") {
            continue;
        }

        let status = read_trimmed(&dir.join("status"));
        let capacity = read_i64(&dir.join("capacity")).map(|v| v.clamp(0, 100) as u8);

        let (energy_now, energy_full) = match (
            read_u64(&dir.join("energy_now")),
            read_u64(&dir.join("energy_full")),
        ) {
            (Some(n), Some(f)) => (Some(n), Some(f)),
            _ => match (
                read_u64(&dir.join("charge_now")),
                read_u64(&dir.join("charge_full")),
            ) {
                (Some(n), Some(f)) => (Some(n), Some(f)),
                _ => (None, None),
            },
        };

        let watts = if let Some(p_uw) = read_i64(&dir.join("power_now")) {
            Some((p_uw.abs() as f64 / 1_000_000.0) as f32)
        } else if let (Some(c_ua), Some(v_uv)) = (
            read_i64(&dir.join("current_now")),
            read_i64(&dir.join("voltage_now")),
        ) {
            Some(((c_ua.abs() as f64 * v_uv.abs() as f64) / 1e12) as f32)
        } else {
            None
        };

        batteries.push(BatteryEntry {
            status,
            capacity,
            energy_now,
            energy_full,
            watts,
        });
    }

    if batteries.is_empty() {
        return out;
    }

    let all_have_energy = batteries
        .iter()
        .all(|b| matches!((b.energy_now, b.energy_full), (Some(_), Some(f)) if f > 0));
    out.battery_pct = if all_have_energy {
        let sum_now: u128 = batteries
            .iter()
            .filter_map(|b| b.energy_now.map(|v| v as u128))
            .sum();
        let sum_full: u128 = batteries
            .iter()
            .filter_map(|b| b.energy_full.map(|v| v as u128))
            .sum();
        if sum_full > 0 {
            Some(
                ((sum_now as f64 * 100.0) / sum_full as f64)
                    .round()
                    .clamp(0.0, 100.0) as u8,
            )
        } else {
            None
        }
    } else {
        let caps: Vec<u32> = batteries
            .iter()
            .filter_map(|b| b.capacity.map(|c| c as u32))
            .collect();
        (!caps.is_empty()).then(|| (caps.iter().sum::<u32>() / caps.len() as u32) as u8)
    };

    out.battery_status = if batteries
        .iter()
        .any(|b| b.status.as_deref() == Some("Charging"))
    {
        Some("Charging".to_string())
    } else if batteries
        .iter()
        .any(|b| b.status.as_deref() == Some("Discharging"))
    {
        Some("Discharging".to_string())
    } else if batteries
        .iter()
        .all(|b| b.status.as_deref() == Some("Full"))
    {
        Some("Full".to_string())
    } else {
        batteries.iter().find_map(|b| b.status.clone())
    };

    let mut total_w = 0.0f32;
    let mut any_w = false;
    for b in &batteries {
        if let Some(w) = b.watts {
            total_w += w;
            any_w = true;
        }
    }
    if any_w {
        out.bat_watts = Some(total_w);
    }

    out
}

pub fn calc_rapl_watts(
    prev_uj: u64,
    cur_uj: u64,
    max_range_uj: Option<u64>,
    elapsed_secs: f64,
) -> Option<f32> {
    if elapsed_secs <= 0.0 {
        return None;
    }
    let delta_uj = if cur_uj >= prev_uj {
        cur_uj - prev_uj
    } else if let Some(max_uj) = max_range_uj {
        if max_uj > prev_uj {
            (max_uj - prev_uj) + cur_uj
        } else {
            return None;
        }
    } else {
        return None;
    };
    Some(((delta_uj as f64 / 1_000_000.0) / elapsed_secs) as f32)
}

pub fn parse_pmic_read_adc(output: &str) -> Option<f32> {
    let mut amps: HashMap<&str, f64> = HashMap::new();
    let mut volts: HashMap<&str, f64> = HashMap::new();

    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(label) = parts.next() else {
            continue;
        };
        let Some(val_part) = parts.next() else {
            continue;
        };
        let Some((_, rhs)) = val_part.split_once('=') else {
            continue;
        };
        if let Some(rail) = label.strip_suffix("_A") {
            if let Ok(a) = rhs.trim_end_matches('A').parse::<f64>() {
                amps.insert(rail, a.abs());
            }
        } else if let Some(rail) = label.strip_suffix("_V") {
            if let Ok(v) = rhs.trim_end_matches('V').parse::<f64>() {
                volts.insert(rail, v.abs());
            }
        }
    }

    let mut total = 0.0f64;
    let mut matched = false;
    for (rail, a) in &amps {
        if let Some(v) = volts.get(rail) {
            total += a * v;
            matched = true;
        }
    }

    matched.then_some(total as f32)
}

fn read_trimmed(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}

fn read_i64(path: &Path) -> Option<i64> {
    read_trimmed(path)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("sentinel_power_test_{}_{}", tag, ts));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_attr(dir: &Path, name: &str, val: &str) {
        fs::write(dir.join(name), val).unwrap();
    }

    #[test]
    fn parses_single_battery_and_ac_from_sysfs() {
        let root = make_temp_dir("single");
        let ac = root.join("AC");
        let bat = root.join("BAT0");
        fs::create_dir_all(&ac).unwrap();
        fs::create_dir_all(&bat).unwrap();

        write_attr(&ac, "type", "Mains\n");
        write_attr(&ac, "online", "0\n");

        write_attr(&bat, "type", "Battery\n");
        write_attr(&bat, "present", "1\n");
        write_attr(&bat, "status", "Discharging\n");
        write_attr(&bat, "capacity", "72\n");
        write_attr(&bat, "power_now", "11500000\n");

        let res = collect_power_supply(&root);
        assert_eq!(res.ac_online, Some(false));
        assert_eq!(res.battery_pct, Some(72));
        assert_eq!(res.battery_status.as_deref(), Some("Discharging"));
        assert!((res.bat_watts.unwrap() - 11.5).abs() < 0.01);

        // Fallback to current_now * voltage_now when power_now is absent
        fs::remove_file(bat.join("power_now")).unwrap();
        write_attr(&bat, "current_now", "-1000000\n");
        write_attr(&bat, "voltage_now", "12000000\n");

        let res2 = collect_power_supply(&root);
        assert!((res2.bat_watts.unwrap() - 12.0).abs() < 0.01);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn aggregates_dual_batteries_and_ignores_device_scope() {
        let root = make_temp_dir("dual");
        let bat0 = root.join("BAT0");
        let bat1 = root.join("BAT1");
        let mouse = root.join("hid-mouse");
        fs::create_dir_all(&bat0).unwrap();
        fs::create_dir_all(&bat1).unwrap();
        fs::create_dir_all(&mouse).unwrap();

        write_attr(&bat0, "type", "Battery\n");
        write_attr(&bat0, "status", "Full\n");
        write_attr(&bat0, "capacity", "100\n");
        write_attr(&bat0, "energy_now", "20000000\n");
        write_attr(&bat0, "energy_full", "20000000\n");
        write_attr(&bat0, "power_now", "0\n");

        write_attr(&bat1, "type", "Battery\n");
        write_attr(&bat1, "status", "Charging\n");
        write_attr(&bat1, "capacity", "50\n");
        write_attr(&bat1, "energy_now", "10000000\n");
        write_attr(&bat1, "energy_full", "20000000\n");
        write_attr(&bat1, "power_now", "15000000\n");

        write_attr(&mouse, "type", "Battery\n");
        write_attr(&mouse, "scope", "Device\n");
        write_attr(&mouse, "status", "Discharging\n");
        write_attr(&mouse, "capacity", "10\n");

        let res = collect_power_supply(&root);
        assert_eq!(res.battery_pct, Some(75));
        assert_eq!(res.battery_status.as_deref(), Some("Charging"));
        assert!((res.bat_watts.unwrap() - 15.0).abs() < 0.01);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_rpi5_pmic_read_adc_power() {
        let sample = "\
         3V7_WL_SW_A current(0)=0.10000000A
         3V7_WL_SW_V volt(8)=3.70000000V
         VDD_CORE_A current(7)=2.00000000A
         VDD_CORE_V volt(15)=0.85000000V
             EXT5V_V volt(24)=5.09123000V
        ";
        let watts = parse_pmic_read_adc(sample).unwrap();
        // 0.1 * 3.7 + 2.0 * 0.85 = 0.37 + 1.70 = 2.07 W
        assert!((watts - 2.07).abs() < 0.01);
        assert!(parse_pmic_read_adc("EXT5V_V volt(24)=5.09V\n").is_none());
    }

    #[test]
    fn computes_rapl_delta_with_wraparound() {
        // Normal delta: 15_000_000 uJ over 3s => 5.0 W
        let w1 = calc_rapl_watts(10_000_000, 25_000_000, Some(100_000_000), 3.0).unwrap();
        assert!((w1 - 5.0).abs() < 0.01);

        // Wraparound: prev=95_000_000, cur=5_000_000, max=100_000_000 => 10_000_000 uJ / 2s => 5.0 W
        let w2 = calc_rapl_watts(95_000_000, 5_000_000, Some(100_000_000), 2.0).unwrap();
        assert!((w2 - 5.0).abs() < 0.01);
    }

    #[test]
    fn does_not_report_zero_battery_draw_on_ac_as_system_power() {
        let root = make_temp_dir("ac_idle");
        let ac = root.join("AC");
        let bat = root.join("BAT0");
        fs::create_dir_all(&ac).unwrap();
        fs::create_dir_all(&bat).unwrap();

        write_attr(&ac, "type", "Mains\n");
        write_attr(&ac, "online", "1\n");

        write_attr(&bat, "type", "Battery\n");
        write_attr(&bat, "status", "Not charging\n");
        write_attr(&bat, "capacity", "99\n");
        write_attr(&bat, "power_now", "0\n");

        let ps = collect_power_supply(&root);
        assert_eq!(ps.battery_pct, Some(99));
        assert_eq!(ps.battery_status.as_deref(), Some("Not charging"));
        assert_eq!(ps.ac_online, Some(true));

        let bat_active = matches!(
            ps.battery_status.as_deref(),
            Some("Charging") | Some("Discharging")
        );
        let active_bat_watts = if bat_active {
            ps.bat_watts.filter(|&w| w > 0.0)
        } else {
            None
        };
        let (watts, source) = select_power_reading(active_bat_watts, None, None, None);
        assert!(watts.is_none());
        assert!(source.is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
