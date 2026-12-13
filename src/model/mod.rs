use chrono::{DateTime, Local, Utc};

pub const HISTORY_LEN: usize = 240;

/// Fixed-capacity ring buffer to prevent unbounded heap growth.
#[derive(Debug, Clone)]
pub struct RingBuf<T: Copy + Default, const N: usize> {
    buf: [T; N],
    head: usize,
    len: usize,
}

impl<T: Copy + Default, const N: usize> Default for RingBuf<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + Default, const N: usize> RingBuf<T, N> {
    pub fn new() -> Self {
        Self {
            buf: [T::default(); N],
            head: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, val: T) {
        if N == 0 {
            return;
        }
        self.buf[self.head] = val;
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Copy elements in chronological order into `out` (cleared first) to reuse allocations.
    pub fn copy_to(&self, out: &mut Vec<T>) {
        out.clear();
        if self.len == 0 || N == 0 {
            return;
        }
        let start = if self.len < N { 0 } else { self.head };
        for i in 0..self.len {
            out.push(self.buf[(start + i) % N]);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectorHealth {
    Healthy,
    Stale(String),
    Unavailable(String),
}

impl Default for CollectorHealth {
    fn default() -> Self {
        Self::Unavailable("not yet collected".to_string())
    }
}

#[derive(Debug, Clone, Default)]
pub struct HostInfo {
    pub hostname: String,
    pub model: Option<String>,
    pub os_name: String,
    pub kernel: String,
    pub arch: String,
    pub uptime_secs: u64,
    pub load_1: f32,
    pub load_5: f32,
    pub load_15: f32,
}

#[derive(Debug, Clone, Default)]
pub struct CpuSnapshot {
    pub health: CollectorHealth,
    pub total_pct: f32,
    pub per_core_pct: Vec<f32>,
    pub history: RingBuf<u16, HISTORY_LEN>,
    pub temp_c: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub max_freq_mhz: Option<u32>,
    pub governor: Option<String>,
    pub throttled_summary: Option<String>,
    pub undervoltage: Option<bool>,
    pub fan_rpm: Option<u32>,
    pub cooling_state: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MemorySnapshot {
    pub health: CollectorHealth,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub used_pct: f32,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_pct: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PowerSnapshot {
    pub power_watts: Option<f32>,
    pub power_source: Option<String>,
    pub battery_pct: Option<u8>,
    pub battery_status: Option<String>,
    pub ac_online: Option<bool>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub rss_bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ProcessSnapshot {
    pub health: CollectorHealth,
    pub total_count: usize,
    pub top_cpu: Vec<ProcessEntry>,
    pub top_mem: Vec<ProcessEntry>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MountEntry {
    pub mount_point: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_pct: f32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct BlockDevice {
    pub name: String,
    pub size_bytes: u64,
    pub model: Option<String>,
    pub transport: Option<String>,
    pub smart_health: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct StorageSnapshot {
    pub health: CollectorHealth,
    pub mounts: Vec<MountEntry>,
    pub read_bps: u64,
    pub write_bps: u64,
    pub block_devices: Vec<BlockDevice>,
}

#[derive(Debug, Clone, Default)]
pub struct NetworkSnapshot {
    pub health: CollectorHealth,
    pub primary_iface: Option<String>,
    pub primary_ip: Option<String>,
    pub secondary_ips: Vec<(String, String)>,
    pub link_state: String,
    pub link_speed_mbps: Option<u32>,
    pub wifi_ssid: Option<String>,
    pub wifi_signal_dbm: Option<i32>,
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    pub rx_history: RingBuf<u64, HISTORY_LEN>,
    pub tx_history: RingBuf<u64, HISTORY_LEN>,
}

#[derive(Debug, Clone)]
pub struct SessionEntry {
    pub user: String,
    pub tty: String,
    pub source: Option<String>,
    pub login_time: String,
    pub is_ssh: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AccessSnapshot {
    pub health: CollectorHealth,
    pub ssh_session_count: usize,
    pub logged_in_users: Vec<String>,
    pub sessions: Vec<SessionEntry>,
    pub failed_ssh_count: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct PeripheralsSnapshot {
    pub health: CollectorHealth,
    pub usb_devices: Vec<String>,
    pub bluetooth_status: Option<String>,
    pub connected_displays: Vec<String>,
    pub cameras: Vec<String>,
    pub buses: Vec<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ServiceStatus {
    pub name: String,
    pub detected: bool,
    pub active: bool,
    pub summary: String,
    pub details: Vec<String>,
    pub health: CollectorHealth,
}

#[derive(Debug, Clone, Default)]
pub struct IntegrationsSnapshot {
    pub services: Vec<ServiceStatus>,
    pub failed_units: Vec<String>,
    pub reboot_required: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct AiQuotaWindow {
    pub window_name: String,
    pub label: String,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub remaining: Option<f64>,
    pub unit: Option<String>,
    pub pct_remaining: Option<f64>,
    pub reset_at: Option<DateTime<Utc>>,
}

impl AiQuotaWindow {
    pub fn pct_used(&self) -> Option<f64> {
        self.pct_remaining.map(|r| (100.0 - r).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone)]
pub struct AiModelGroup {
    pub name: String,
    pub windows: Vec<AiQuotaWindow>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct AiProviderQuota {
    pub provider: String,
    pub source: String,
    pub health: CollectorHealth,
    pub last_updated: Option<DateTime<Local>>,
    pub stale_after_secs: u64,
    pub groups: Vec<AiModelGroup>,
}

#[derive(Debug, Clone, Default)]
pub struct AiUsageSnapshot {
    pub providers: Vec<AiProviderQuota>,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub host: HostInfo,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub power: PowerSnapshot,
    pub processes: ProcessSnapshot,
    pub storage: StorageSnapshot,
    pub network: NetworkSnapshot,
    pub access: AccessSnapshot,
    pub peripherals: PeripheralsSnapshot,
    pub integrations: IntegrationsSnapshot,
    pub ai: AiUsageSnapshot,
    pub last_render_update: Option<DateTime<Local>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buf_wraps_and_preserves_order() {
        let mut rb = RingBuf::<u16, 4>::new();
        assert!(rb.is_empty());
        rb.push(10);
        rb.push(20);
        rb.push(30);
        let mut out = Vec::new();
        rb.copy_to(&mut out);
        assert_eq!(out, vec![10, 20, 30]);

        rb.push(40);
        rb.push(50);
        rb.push(60);
        assert_eq!(rb.len(), 4);
        rb.copy_to(&mut out);
        assert_eq!(out, vec![30, 40, 50, 60]);
    }
}
