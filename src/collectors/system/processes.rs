use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, ProcessEntry, Snapshot};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;

#[derive(Clone, Copy)]
struct ProcSample {
    pid: u32,
    cpu_pct: f32,
    rss_bytes: u64,
}

pub struct ProcessCollector {
    max_entries: usize,
    prev_pid_ticks: HashMap<u32, u64>,
    next_pid_ticks: HashMap<u32, u64>,
    samples: Vec<ProcSample>,
    prev_total_ticks: Option<u64>,
    page_size: u64,
    num_cpus: f32,
    buf: String,
    path_buf: String,
}

impl ProcessCollector {
    pub fn new(max_entries: usize) -> Self {
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
        let num_cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as f32;
        Self {
            max_entries: max_entries.clamp(1, 16),
            prev_pid_ticks: HashMap::with_capacity(256),
            next_pid_ticks: HashMap::with_capacity(256),
            samples: Vec::with_capacity(256),
            prev_total_ticks: None,
            page_size,
            num_cpus,
            buf: String::with_capacity(512),
            path_buf: String::with_capacity(32),
        }
    }
}

impl SystemCollector for ProcessCollector {
    fn name(&self) -> &'static str {
        "processes"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        let total_ticks = read_total_jiffies(&mut self.buf);
        let delta_total = match (self.prev_total_ticks, total_ticks) {
            (Some(prev), Some(cur)) if cur > prev => Some(cur - prev),
            _ => None,
        };
        if let Some(t) = total_ticks {
            self.prev_total_ticks = Some(t);
        }

        let Ok(entries) = fs::read_dir("/proc") else {
            snap.processes.health = CollectorHealth::Unavailable("/proc unreadable".into());
            return;
        };

        self.next_pid_ticks.clear();
        self.samples.clear();

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(name_str) = fname.to_str() else {
                continue;
            };
            let Ok(pid) = name_str.parse::<u32>() else {
                continue;
            };

            self.path_buf.clear();
            let _ = write!(self.path_buf, "/proc/{}/stat", pid);
            self.buf.clear();
            let Ok(mut f) = fs::File::open(&self.path_buf) else {
                continue;
            };
            if f.read_to_string(&mut self.buf).is_err() {
                continue;
            }
            let Some((proc_ticks, rss_pages)) = parse_proc_pid_stat_nums(&self.buf) else {
                continue;
            };

            self.next_pid_ticks.insert(pid, proc_ticks);
            let cpu_pct = match (delta_total, self.prev_pid_ticks.get(&pid)) {
                (Some(dt), Some(&prev_t)) if proc_ticks >= prev_t && dt > 0 => {
                    let dp = proc_ticks - prev_t;
                    ((dp as f64 / dt as f64) * 100.0 * self.num_cpus as f64) as f32
                }
                _ => 0.0,
            };

            self.samples.push(ProcSample {
                pid,
                cpu_pct,
                rss_bytes: rss_pages * self.page_size,
            });
        }

        std::mem::swap(&mut self.prev_pid_ticks, &mut self.next_pid_ticks);
        snap.processes.total_count = self.samples.len();

        self.samples.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.rss_bytes.cmp(&a.rss_bytes))
        });
        snap.processes.top_cpu.clear();
        for s in self.samples.iter().take(self.max_entries) {
            snap.processes.top_cpu.push(ProcessEntry {
                pid: s.pid,
                name: read_pid_comm(s.pid),
                cpu_pct: s.cpu_pct,
                rss_bytes: s.rss_bytes,
            });
        }

        self.samples.sort_by_key(|a| std::cmp::Reverse(a.rss_bytes));
        snap.processes.top_mem.clear();
        for s in self.samples.iter().take(self.max_entries) {
            snap.processes.top_mem.push(ProcessEntry {
                pid: s.pid,
                name: read_pid_comm(s.pid),
                cpu_pct: s.cpu_pct,
                rss_bytes: s.rss_bytes,
            });
        }
        snap.processes.health = CollectorHealth::Healthy;
    }
}

fn read_total_jiffies(buf: &mut String) -> Option<u64> {
    buf.clear();
    let mut f = fs::File::open("/proc/stat").ok()?;
    f.read_to_string(buf).ok()?;
    let line = buf.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let mut sum: u64 = 0;
    for p in parts {
        sum = sum.saturating_add(p.parse::<u64>().unwrap_or(0));
    }
    Some(sum)
}

fn read_pid_comm(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{}/comm", pid))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| pid.to_string())
}

fn parse_proc_pid_stat_nums(line: &str) -> Option<(u64, u64)> {
    let rparen = line.rfind(')')?;
    let rest = line.get(rparen + 2..)?;
    let mut fields = rest.split_whitespace();
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    let rss: u64 = fields.nth(8)?.parse().ok()?;
    Some((utime + stime, rss))
}

/// Parse `/proc/<pid>/stat` safely even when `comm` contains spaces or parentheses.
#[allow(dead_code)]
pub fn parse_proc_pid_stat(line: &str) -> Option<(String, u64, u64)> {
    let lparen = line.find('(')?;
    let rparen = line.rfind(')')?;
    if rparen <= lparen {
        return None;
    }
    let comm = line[lparen + 1..rparen].to_string();
    let rest = line.get(rparen + 2..)?;
    let mut fields = rest.split_whitespace();
    // Fields after ')':
    // 0:state 1:ppid 2:pgrp 3:session 4:tty_nr 5:tpgid 6:flags 7:minflt 8:cminflt
    // 9:majflt 10:cmajflt 11:utime 12:stime 13:cutime 14:cstime 15:priority 16:nice
    // 17:num_threads 18:itrealvalue 19:starttime 20:vsize 21:rss
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    // skip 13..=20 (8 fields), then 21 is rss
    let rss: u64 = fields.nth(8)?.parse().ok()?;
    Some((comm, utime + stime, rss))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pid_stat_with_spaces_in_comm() {
        let sample = "1234 (my (weird) proc) S 1 1234 1234 0 -1 4194304 100 0 0 0 150 50 0 0 20 0 1 0 1000 10485760 2500 18446744073709551615";
        let (comm, ticks, rss) = parse_proc_pid_stat(sample).unwrap();
        assert_eq!(comm, "my (weird) proc");
        assert_eq!(ticks, 200);
        assert_eq!(rss, 2500);
    }
}
