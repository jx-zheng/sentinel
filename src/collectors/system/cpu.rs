use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, Snapshot};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
struct CpuTimes {
    total: u64,
    idle: u64,
}

pub struct CpuCollector {
    prev_total: Option<CpuTimes>,
    prev_cores: Vec<CpuTimes>,
    buf: String,
    thermal_path: Option<String>,
    volt_alarm_path: Option<String>,
    vcgencmd_path: Option<String>,
    fan_path: Option<String>,
    cooling_dir: Option<String>,
    last_slow_check: Option<Instant>,
    cached_throttled: Option<String>,
    cached_undervolt: Option<bool>,
    last_freq_meta: Option<Instant>,
    cached_max_freq_mhz: Option<u32>,
    cached_governor: Option<String>,
}

impl CpuCollector {
    pub fn new() -> Self {
        let thermal_path = find_thermal_path();
        let volt_alarm_path = find_hwmon_alarm_path();
        let vcgencmd_path = if Path::new("/dev/vcio").exists() {
            find_binary("vcgencmd").map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        };
        let (fan_path, cooling_dir) = find_fan_or_cooling_paths();

        Self {
            prev_total: None,
            prev_cores: Vec::new(),
            buf: String::with_capacity(2048),
            thermal_path,
            volt_alarm_path,
            vcgencmd_path,
            fan_path,
            cooling_dir,
            last_slow_check: None,
            cached_throttled: None,
            cached_undervolt: None,
            last_freq_meta: None,
            cached_max_freq_mhz: None,
            cached_governor: None,
        }
    }
}

impl SystemCollector for CpuCollector {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        self.buf.clear();
        let Ok(mut f) = fs::File::open("/proc/stat") else {
            snap.cpu.health = CollectorHealth::Unavailable("/proc/stat unreadable".into());
            return;
        };
        if f.read_to_string(&mut self.buf).is_err() {
            snap.cpu.health = CollectorHealth::Unavailable("/proc/stat read failed".into());
            return;
        }

        let parsed = parse_proc_stat(&self.buf);
        if let Some((total, cores)) = parsed {
            if let Some(prev) = self.prev_total {
                let pct = calc_cpu_pct(prev, total);
                snap.cpu.total_pct = pct;
                snap.cpu.history.push((pct * 10.0).round() as u16);
            }
            self.prev_total = Some(total);

            if self.prev_cores.len() == cores.len() {
                snap.cpu.per_core_pct.clear();
                for (prev, cur) in self.prev_cores.iter().zip(cores.iter()) {
                    snap.cpu.per_core_pct.push(calc_cpu_pct(*prev, *cur));
                }
            } else {
                snap.cpu.per_core_pct = vec![0.0; cores.len()];
            }
            self.prev_cores = cores;
            snap.cpu.health = CollectorHealth::Healthy;
        } else {
            snap.cpu.health = CollectorHealth::Unavailable("failed to parse /proc/stat".into());
        }

        snap.cpu.temp_c = self
            .thermal_path
            .as_deref()
            .and_then(|p| read_millideg_c(p, &mut self.buf));

        snap.cpu.freq_mhz = read_khz_as_mhz(
            "/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
            &mut self.buf,
        );

        let freq_meta_due = self
            .last_freq_meta
            .map(|t| t.elapsed() >= Duration::from_secs(30))
            .unwrap_or(true);
        if freq_meta_due {
            self.last_freq_meta = Some(Instant::now());
            self.cached_max_freq_mhz = read_khz_as_mhz(
                "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
                &mut self.buf,
            );
            self.cached_governor = read_trimmed(
                "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor",
                &mut self.buf,
            );
        }
        snap.cpu.max_freq_mhz = self.cached_max_freq_mhz;
        snap.cpu.governor.clone_from(&self.cached_governor);

        // Undervoltage / throttling: prefer /sys hwmon alarm (zero-cost, no sudo)
        if let Some(ref alarm_path) = self.volt_alarm_path {
            if let Some(raw) = read_trimmed(alarm_path, &mut self.buf) {
                let alarm = raw == "1";
                snap.cpu.undervoltage = Some(alarm);
                snap.cpu.throttled_summary = Some(if alarm {
                    "UNDERVOLTAGE".to_string()
                } else {
                    "OK".to_string()
                });
            }
        } else if let Some(ref vcg) = self.vcgencmd_path {
            let due = self
                .last_slow_check
                .map(|t| t.elapsed() >= Duration::from_secs(10))
                .unwrap_or(true);
            if due {
                self.last_slow_check = Some(Instant::now());
                if let Ok(out) =
                    run_command_timeout(vcg, &["get_throttled"], Duration::from_secs(1), 512)
                {
                    if out.status_code == Some(0) {
                        if let Some(hex) = out.stdout.trim().strip_prefix("throttled=0x") {
                            if let Ok(bits) = u32::from_str_radix(hex, 16) {
                                self.cached_undervolt = Some((bits & 0x1) != 0);
                                self.cached_throttled = Some(if bits == 0 {
                                    "OK".to_string()
                                } else {
                                    format!("0x{:x}", bits)
                                });
                            }
                        }
                    }
                }
            }
            snap.cpu.undervoltage = self.cached_undervolt;
            snap.cpu
                .throttled_summary
                .clone_from(&self.cached_throttled);
        }

        let (fan_rpm, cooling) =
            read_fan_or_cooling(self.fan_path.as_deref(), self.cooling_dir.as_deref());
        snap.cpu.fan_rpm = fan_rpm;
        snap.cpu.cooling_state = cooling;
    }
}

fn parse_proc_stat(content: &str) -> Option<(CpuTimes, Vec<CpuTimes>)> {
    let mut total = None;
    let mut cores = Vec::new();

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(label) = parts.next() else {
            continue;
        };
        if label == "cpu" {
            total = parse_cpu_line(parts);
        } else if let Some(rest) = label.strip_prefix("cpu") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Some(ct) = parse_cpu_line(parts) {
                    cores.push(ct);
                }
            }
        } else if total.is_some() {
            break;
        }
    }

    total.map(|t| (t, cores))
}

fn parse_cpu_line<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<CpuTimes> {
    let user: u64 = parts.next()?.parse().ok()?;
    let nice: u64 = parts.next()?.parse().ok()?;
    let system: u64 = parts.next()?.parse().ok()?;
    let idle: u64 = parts.next()?.parse().ok()?;
    let iowait: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let irq: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let softirq: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let steal: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

    let idle_all = idle + iowait;
    let total = user + nice + system + idle_all + irq + softirq + steal;
    Some(CpuTimes {
        total,
        idle: idle_all,
    })
}

fn calc_cpu_pct(prev: CpuTimes, cur: CpuTimes) -> f32 {
    let total_d = cur.total.saturating_sub(prev.total);
    let idle_d = cur.idle.saturating_sub(prev.idle);
    if total_d == 0 {
        return 0.0;
    }
    let active = total_d.saturating_sub(idle_d);
    ((active as f64 / total_d as f64) * 100.0).clamp(0.0, 100.0) as f32
}

fn find_thermal_path() -> Option<String> {
    let Ok(entries) = fs::read_dir("/sys/class/thermal") else {
        return None;
    };
    let mut fallback = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("thermal_zone") {
            continue;
        }
        let temp_p = entry.path().join("temp");
        if !temp_p.is_file() {
            continue;
        }
        let zone_type = fs::read_to_string(entry.path().join("type"))
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let temp_str = temp_p.to_string_lossy().into_owned();
        if zone_type.contains("cpu") || zone_type.contains("x86_pkg") || zone_type.contains("soc") {
            return Some(temp_str);
        }
        if fallback.is_none() {
            fallback = Some(temp_str);
        }
    }
    fallback
}

fn find_hwmon_alarm_path() -> Option<String> {
    let Ok(entries) = fs::read_dir("/sys/class/hwmon") else {
        return None;
    };
    for entry in entries.flatten() {
        let name = fs::read_to_string(entry.path().join("name"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if name == "rpi_volt" {
            let alarm = entry.path().join("in0_lcrit_alarm");
            if alarm.is_file() {
                return Some(alarm.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn read_into_buf<'a>(path: &str, buf: &'a mut String) -> Option<&'a str> {
    buf.clear();
    let mut f = fs::File::open(path).ok()?;
    f.read_to_string(buf).ok()?;
    Some(buf.trim())
}

fn read_trimmed(path: &str, buf: &mut String) -> Option<String> {
    let s = read_into_buf(path, buf)?;
    (!s.is_empty()).then(|| s.to_string())
}

fn read_millideg_c(path: &str, buf: &mut String) -> Option<f32> {
    let val: f32 = read_into_buf(path, buf)?.parse().ok()?;
    Some(if val > 1000.0 { val / 1000.0 } else { val })
}

fn read_khz_as_mhz(path: &str, buf: &mut String) -> Option<u32> {
    let khz: u32 = read_into_buf(path, buf)?.parse().ok()?;
    Some(khz / 1000)
}

fn find_fan_or_cooling_paths() -> (Option<String>, Option<String>) {
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            for fan in &["fan1_input", "fan2_input"] {
                let p = entry.path().join(fan);
                if p.is_file() {
                    return (Some(p.to_string_lossy().into_owned()), None);
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with("cooling_device") {
                continue;
            }
            let ctype = fs::read_to_string(entry.path().join("type"))
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if ctype.contains("fan") {
                return (None, Some(entry.path().to_string_lossy().into_owned()));
            }
        }
    }
    (None, None)
}

fn read_fan_or_cooling(
    fan_path: Option<&str>,
    cooling_dir: Option<&str>,
) -> (Option<u32>, Option<String>) {
    if let Some(p) = fan_path {
        if let Ok(raw) = fs::read_to_string(p) {
            if let Ok(rpm) = raw.trim().parse::<u32>() {
                return (Some(rpm), None);
            }
        }
    }
    if let Some(dir) = cooling_dir {
        let base = Path::new(dir);
        let cur = fs::read_to_string(base.join("cur_state"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let max = fs::read_to_string(base.join("max_state"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if !cur.is_empty() && !max.is_empty() {
            return (None, Some(format!("{}/{}", cur, max)));
        }
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_computes_delta() {
        let s1 = "cpu  100 0 50 850 0 0 0 0 0 0\ncpu0 50 0 25 425 0 0 0 0 0 0\ncpu1 50 0 25 425 0 0 0 0 0 0\nintr 123\n";
        let s2 = "cpu  150 0 100 950 0 0 0 0 0 0\ncpu0 80 0 45 475 0 0 0 0 0 0\ncpu1 70 0 55 475 0 0 0 0 0 0\n";

        let (t1, c1) = parse_proc_stat(s1).unwrap();
        let (t2, c2) = parse_proc_stat(s2).unwrap();
        assert_eq!(c1.len(), 2);
        assert_eq!(c2.len(), 2);

        let pct = calc_cpu_pct(t1, t2);
        // total delta = 200, idle delta = 100 => 50%
        assert!((pct - 50.0).abs() < 0.1);
    }
}
