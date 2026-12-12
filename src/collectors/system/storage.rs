use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::config::StorageConfig;
use crate::model::{BlockDevice, CollectorHealth, MountEntry, Snapshot};
use std::collections::HashSet;
use std::ffi::CString;
use std::fs;
use std::time::{Duration, Instant};

pub struct StorageCollector {
    cfg: StorageConfig,
    prev_disk_sectors: Option<(u64, u64, Instant)>,
    smartctl_path: Option<String>,
    cached_smart: Vec<(String, String)>,
    last_smart_check: Option<Instant>,
}

impl StorageCollector {
    pub fn new(cfg: StorageConfig) -> Self {
        let smartctl_path = find_binary("smartctl").map(|p| p.to_string_lossy().into_owned());
        Self {
            cfg,
            prev_disk_sectors: None,
            smartctl_path,
            cached_smart: Vec::new(),
            last_smart_check: None,
        }
    }
}

impl SystemCollector for StorageCollector {
    fn name(&self) -> &'static str {
        "storage"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        match fs::read_to_string("/proc/mounts") {
            Ok(raw) => {
                snap.storage.mounts = collect_mounts(&raw, &self.cfg);
                snap.storage.health = CollectorHealth::Healthy;
            }
            Err(_) => {
                snap.storage.health =
                    CollectorHealth::Unavailable("/proc/mounts unreadable".into());
            }
        }

        if let Ok(diskstats) = fs::read_to_string("/proc/diskstats") {
            let (read_sec, write_sec) = parse_diskstats_totals(&diskstats);
            let now = Instant::now();
            if let Some((prev_r, prev_w, prev_t)) = self.prev_disk_sectors {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if dt > 0.05 {
                    let dr = read_sec.saturating_sub(prev_r) * 512;
                    let dw = write_sec.saturating_sub(prev_w) * 512;
                    snap.storage.read_bps = (dr as f64 / dt) as u64;
                    snap.storage.write_bps = (dw as f64 / dt) as u64;
                }
            }
            self.prev_disk_sectors = Some((read_sec, write_sec, now));
        }

        let mut devices = read_block_devices();
        if let Some(ref smartctl) = self.smartctl_path {
            let due = self
                .last_smart_check
                .map(|t| t.elapsed() >= Duration::from_secs(300))
                .unwrap_or(true);
            if due {
                self.last_smart_check = Some(Instant::now());
                self.cached_smart.clear();
                for dev in &devices {
                    if dev.name.starts_with("sd") || dev.name.starts_with("nvme") {
                        let dev_path = format!("/dev/{}", dev.name);
                        if let Ok(out) = run_command_timeout(
                            smartctl,
                            &["-H", "-n", "standby", &dev_path],
                            Duration::from_secs(2),
                            2048,
                        ) {
                            if out.status_code == Some(0) {
                                if let Some(status) = parse_smart_health(&out.stdout) {
                                    self.cached_smart.push((dev.name.clone(), status));
                                }
                            }
                        }
                    }
                }
            }
            for dev in &mut devices {
                if let Some((_, st)) = self.cached_smart.iter().find(|(n, _)| n == &dev.name) {
                    dev.smart_health = Some(st.clone());
                }
            }
        }
        snap.storage.block_devices = devices;
    }
}

fn collect_mounts(proc_mounts: &str, cfg: &StorageConfig) -> Vec<MountEntry> {
    let mut seen_mounts = HashSet::new();
    let mut result = Vec::new();

    for line in proc_mounts.lines() {
        let mut parts = line.split_whitespace();
        let Some(_dev) = parts.next() else { continue };
        let Some(mount_point) = parts.next() else {
            continue;
        };
        let Some(fs_type) = parts.next() else {
            continue;
        };

        let mount_unescaped = mount_point.replace("\\040", " ");
        if !seen_mounts.insert(mount_unescaped.clone()) {
            continue;
        }

        if !should_include_mount(&mount_unescaped, fs_type, cfg) {
            continue;
        }

        if let Some((total, free)) = statvfs_bytes(&mount_unescaped) {
            if total == 0 {
                continue;
            }
            let used = total.saturating_sub(free);
            let used_pct = (used as f64 / total as f64 * 100.0) as f32;
            result.push(MountEntry {
                mount_point: mount_unescaped,
                fs_type: fs_type.to_string(),
                total_bytes: total,
                used_bytes: used,
                free_bytes: free,
                used_pct,
            });
        }
    }

    result.sort_by(|a, b| {
        if a.mount_point == "/" {
            std::cmp::Ordering::Less
        } else if b.mount_point == "/" {
            std::cmp::Ordering::Greater
        } else {
            a.mount_point.cmp(&b.mount_point)
        }
    });
    result.truncate(8);
    result
}

pub fn should_include_mount(mount_point: &str, fs_type: &str, cfg: &StorageConfig) -> bool {
    if !cfg.include_mounts.is_empty() {
        return cfg.include_mounts.iter().any(|m| m == mount_point);
    }
    if cfg.exclude_fs_types.iter().any(|t| t == fs_type) {
        return false;
    }
    for ex in &cfg.exclude_mounts {
        if mount_point == ex || mount_point.starts_with(&format!("{}/", ex.trim_end_matches('/'))) {
            return false;
        }
    }
    true
}

fn statvfs_bytes(path: &str) -> Option<(u64, u64)> {
    let c_path = CString::new(path).ok()?;
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut vfs) };
    if rc != 0 {
        return None;
    }
    let frsize = if vfs.f_frsize > 0 {
        vfs.f_frsize as u64
    } else {
        vfs.f_bsize as u64
    };
    let total = (vfs.f_blocks as u64).saturating_mul(frsize);
    let free = (vfs.f_bavail as u64).saturating_mul(frsize);
    Some((total, free))
}

pub fn parse_diskstats_totals(content: &str) -> (u64, u64) {
    let mut read_sectors: u64 = 0;
    let mut write_sectors: u64 = 0;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(_major) = parts.next() else { continue };
        let Some(_minor) = parts.next() else { continue };
        let Some(dev) = parts.next() else { continue };

        // Count whole physical disks only (avoid double-counting partitions and loop/ram)
        if !is_whole_block_device(dev) {
            continue;
        }
        // fields after dev:
        // 0:reads_completed 1:reads_merged 2:sectors_read 3:ms_reading
        // 4:writes_completed 5:writes_merged 6:sectors_written
        let Some(sec_r) = parts.nth(2).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let Some(sec_w) = parts.nth(3).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        read_sectors = read_sectors.saturating_add(sec_r);
        write_sectors = write_sectors.saturating_add(sec_w);
    }
    (read_sectors, write_sectors)
}

fn is_whole_block_device(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
        return false;
    }
    if name.starts_with("mmcblk") || name.starts_with("nvme") {
        // mmcblk0 is whole, mmcblk0p1 is partition; nvme0n1 is whole, nvme0n1p1 is partition
        return !name.contains('p')
            || !name
                .rsplit('p')
                .next()
                .map(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false);
    }
    if name.starts_with("sd") || name.starts_with("vd") || name.starts_with("hd") {
        return !name
            .bytes()
            .last()
            .map(|b| b.is_ascii_digit())
            .unwrap_or(false);
    }
    false
}

fn read_block_devices() -> Vec<BlockDevice> {
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_whole_block_device(&name) {
            continue;
        }
        let size_sectors: u64 = fs::read_to_string(entry.path().join("size"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if size_sectors == 0 {
            continue;
        }
        let model = fs::read_to_string(entry.path().join("device/model"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let transport = if name.starts_with("mmcblk") {
            Some("mmc".to_string())
        } else if name.starts_with("nvme") {
            Some("nvme".to_string())
        } else {
            None
        };
        list.push(BlockDevice {
            name,
            size_bytes: size_sectors * 512,
            model,
            transport,
            smart_health: None,
        });
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list.truncate(8);
    list
}

fn parse_smart_health(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        if line.contains("PASSED") {
            return Some("PASSED".to_string());
        }
        if line.contains("FAILED") {
            return Some("FAILED".to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_noisy_mounts() {
        let cfg = StorageConfig::default();
        assert!(should_include_mount("/", "ext4", &cfg));
        assert!(should_include_mount("/boot/firmware", "vfat", &cfg));
        assert!(!should_include_mount("/snap/snapd/27740", "squashfs", &cfg));
        assert!(!should_include_mount("/run/user/1000", "tmpfs", &cfg));
        assert!(!should_include_mount("/proc", "proc", &cfg));
    }

    #[test]
    fn parses_diskstats_whole_disks_only() {
        let sample = "\
 179       0 mmcblk0 100 0 1000 10 50 0 2000 20 0 0 0 0 0 0 0 0 0
 179       1 mmcblk0p1 50 0 500 5 10 0 100 2 0 0 0 0 0 0 0 0 0
   7       0 loop0 10 0 100 1 0 0 0 0 0 0 0 0 0 0 0 0 0
";
        assert_eq!(parse_diskstats_totals(sample), (1000, 2000));
    }
}
