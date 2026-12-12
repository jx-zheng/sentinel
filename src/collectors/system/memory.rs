use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, MemorySnapshot, Snapshot};
use std::fs;
use std::io::Read;

pub struct MemoryCollector {
    buf: String,
}

impl MemoryCollector {
    pub fn new() -> Self {
        Self {
            buf: String::with_capacity(2048),
        }
    }
}

impl SystemCollector for MemoryCollector {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        self.buf.clear();
        let Ok(mut f) = fs::File::open("/proc/meminfo") else {
            snap.memory.health = CollectorHealth::Unavailable("/proc/meminfo unreadable".into());
            return;
        };
        if f.read_to_string(&mut self.buf).is_err() {
            snap.memory.health = CollectorHealth::Unavailable("/proc/meminfo read failed".into());
            return;
        }
        snap.memory = parse_meminfo(&self.buf);
    }
}

pub fn parse_meminfo(content: &str) -> MemorySnapshot {
    let mut mem_total_kb: u64 = 0;
    let mut mem_avail_kb: Option<u64> = None;
    let mut mem_free_kb: u64 = 0;
    let mut buffers_kb: u64 = 0;
    let mut cached_kb: u64 = 0;
    let mut swap_total_kb: u64 = 0;
    let mut swap_free_kb: u64 = 0;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let val = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        match key {
            "MemTotal" => mem_total_kb = val,
            "MemAvailable" => mem_avail_kb = Some(val),
            "MemFree" => mem_free_kb = val,
            "Buffers" => buffers_kb = val,
            "Cached" => cached_kb = val,
            "SwapTotal" => swap_total_kb = val,
            "SwapFree" => swap_free_kb = val,
            _ => {}
        }
    }

    let avail_kb = mem_avail_kb.unwrap_or_else(|| mem_free_kb + buffers_kb + cached_kb);
    let total_bytes = mem_total_kb * 1024;
    let available_bytes = avail_kb.min(mem_total_kb) * 1024;
    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let used_pct = if total_bytes > 0 {
        (used_bytes as f64 / total_bytes as f64 * 100.0) as f32
    } else {
        0.0
    };

    let swap_total_bytes = swap_total_kb * 1024;
    let swap_used_bytes = swap_total_kb.saturating_sub(swap_free_kb) * 1024;
    let swap_pct = if swap_total_bytes > 0 {
        (swap_used_bytes as f64 / swap_total_bytes as f64 * 100.0) as f32
    } else {
        0.0
    };

    MemorySnapshot {
        health: if total_bytes > 0 {
            CollectorHealth::Healthy
        } else {
            CollectorHealth::Unavailable("MemTotal missing".into())
        },
        total_bytes,
        available_bytes,
        used_bytes,
        used_pct,
        swap_total_bytes,
        swap_used_bytes,
        swap_pct,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_values() {
        let sample = "\
MemTotal:        8000000 kB
MemFree:         2000000 kB
MemAvailable:    6000000 kB
SwapTotal:       1000000 kB
SwapFree:         750000 kB
";
        let m = parse_meminfo(sample);
        assert_eq!(m.health, CollectorHealth::Healthy);
        assert_eq!(m.total_bytes, 8_000_000 * 1024);
        assert_eq!(m.used_bytes, 2_000_000 * 1024);
        assert!((m.used_pct - 25.0).abs() < 0.01);
        assert_eq!(m.swap_used_bytes, 250_000 * 1024);
        assert!((m.swap_pct - 25.0).abs() < 0.01);
    }
}
