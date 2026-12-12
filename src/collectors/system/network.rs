use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, Snapshot};
use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::io::Read;
use std::time::{Duration, Instant};

pub struct NetworkCollector {
    prev_bytes: HashMap<String, (u64, u64)>,
    prev_time: Option<Instant>,
    buf: String,
    iwgetid_path: Option<String>,
    iw_path: Option<String>,
    last_wifi_check: Option<Instant>,
    cached_ssid: Option<String>,
    last_meta_check: Option<Instant>,
    cached_default_iface: Option<String>,
    cached_addrs: HashMap<String, String>,
    cached_link_state: String,
    cached_link_speed: Option<u32>,
}

impl NetworkCollector {
    pub fn new() -> Self {
        Self {
            prev_bytes: HashMap::with_capacity(8),
            prev_time: None,
            buf: String::with_capacity(2048),
            iwgetid_path: find_binary("iwgetid").map(|p| p.to_string_lossy().into_owned()),
            iw_path: find_binary("iw").map(|p| p.to_string_lossy().into_owned()),
            last_wifi_check: None,
            cached_ssid: None,
            last_meta_check: None,
            cached_default_iface: None,
            cached_addrs: HashMap::new(),
            cached_link_state: "unknown".to_string(),
            cached_link_speed: None,
        }
    }
}

impl SystemCollector for NetworkCollector {
    fn name(&self) -> &'static str {
        "network"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        let now = Instant::now();
        let meta_due = self
            .last_meta_check
            .map(|t| now.duration_since(t) >= Duration::from_secs(10))
            .unwrap_or(true);
        if meta_due {
            self.last_meta_check = Some(now);
            self.cached_default_iface = read_default_route_iface();
            self.cached_addrs = read_interface_ipv4s();
        }

        self.buf.clear();
        let Ok(mut f) = fs::File::open("/proc/net/dev") else {
            snap.network.health = CollectorHealth::Unavailable("/proc/net/dev unreadable".into());
            return;
        };
        if f.read_to_string(&mut self.buf).is_err() {
            snap.network.health = CollectorHealth::Unavailable("/proc/net/dev read failed".into());
            return;
        }

        let counters = parse_proc_net_dev(&self.buf);
        let primary = self.cached_default_iface.clone().or_else(|| {
            counters
                .iter()
                .find(|(n, _, _)| n != "lo" && self.cached_addrs.contains_key(n))
                .map(|(n, _, _)| n.clone())
        });

        let dt = self
            .prev_time
            .map(|t| now.duration_since(t).as_secs_f64())
            .unwrap_or(0.0);

        if let Some(ref iface) = primary {
            if meta_due {
                self.cached_link_state =
                    fs::read_to_string(format!("/sys/class/net/{}/operstate", iface))
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|_| "unknown".to_string());
                self.cached_link_speed =
                    fs::read_to_string(format!("/sys/class/net/{}/speed", iface))
                        .ok()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .filter(|&v| v > 0)
                        .map(|v| v as u32);
            }

            snap.network.primary_iface = Some(iface.clone());
            snap.network.primary_ip = self.cached_addrs.get(iface).cloned();
            snap.network.link_state.clone_from(&self.cached_link_state);
            snap.network.link_speed_mbps = self.cached_link_speed;

            if let Some((_, rx, tx)) = counters.iter().find(|(n, _, _)| n == iface) {
                snap.network.rx_total_bytes = *rx;
                snap.network.tx_total_bytes = *tx;
                if dt > 0.05 {
                    if let Some(&(prev_rx, prev_tx)) = self.prev_bytes.get(iface) {
                        let rx_bps = (rx.saturating_sub(prev_rx) as f64 / dt) as u64;
                        let tx_bps = (tx.saturating_sub(prev_tx) as f64 / dt) as u64;
                        snap.network.rx_bps = rx_bps;
                        snap.network.tx_bps = tx_bps;
                        snap.network.rx_history.push(rx_bps);
                        snap.network.tx_history.push(tx_bps);
                    }
                }
            }

            // Wi-Fi signal from /proc/net/wireless + cached SSID lookup
            self.buf.clear();
            if let Ok(mut wf) = fs::File::open("/proc/net/wireless") {
                if wf.read_to_string(&mut self.buf).is_ok() {
                    snap.network.wifi_signal_dbm = parse_wireless_dbm(&self.buf, iface);
                    if snap.network.wifi_signal_dbm.is_some() {
                        let due = self
                            .last_wifi_check
                            .map(|t| t.elapsed() >= Duration::from_secs(15))
                            .unwrap_or(true);
                        if due {
                            self.last_wifi_check = Some(now);
                            self.cached_ssid = query_wifi_ssid(
                                iface,
                                self.iwgetid_path.as_deref(),
                                self.iw_path.as_deref(),
                            );
                        }
                        snap.network.wifi_ssid.clone_from(&self.cached_ssid);
                    } else {
                        snap.network.wifi_ssid = None;
                    }
                }
            }
        } else {
            snap.network.primary_iface = None;
            snap.network.link_state = "down".to_string();
        }

        if meta_due {
            snap.network.secondary_ips = self
                .cached_addrs
                .iter()
                .filter(|(k, _)| {
                    k.as_str() != "lo" && Some(*k) != snap.network.primary_iface.as_ref()
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            snap.network.secondary_ips.sort_by(|a, b| a.0.cmp(&b.0));
        }

        self.prev_bytes.clear();
        for (name, rx, tx) in counters {
            self.prev_bytes.insert(name, (rx, tx));
        }
        self.prev_time = Some(now);
        snap.network.health = CollectorHealth::Healthy;
    }
}

fn read_default_route_iface() -> Option<String> {
    let raw = fs::read_to_string("/proc/net/route").ok()?;
    for line in raw.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let Some(iface) = parts.next() else { continue };
        let Some(dest) = parts.next() else { continue };
        if dest == "00000000" {
            return Some(iface.to_string());
        }
    }
    None
}

fn read_interface_ipv4s() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return map;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_INET {
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                    .to_string_lossy()
                    .into_owned();
                map.entry(name).or_insert_with(|| ip.to_string());
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    map
}

pub fn parse_proc_net_dev(content: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in content.lines().skip(2) {
        let Some((iface_raw, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface_raw.trim();
        let mut cols = rest.split_whitespace();
        let Some(rx_bytes) = cols.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        // Skip 7 rx fields to get tx_bytes (col index 8 after rx_bytes)
        let Some(tx_bytes) = cols.nth(7).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        out.push((iface.to_string(), rx_bytes, tx_bytes));
    }
    out
}

pub fn parse_wireless_dbm(content: &str, target_iface: &str) -> Option<i32> {
    for line in content.lines().skip(2) {
        let Some((iface_raw, rest)) = line.split_once(':') else {
            continue;
        };
        if iface_raw.trim() != target_iface {
            continue;
        }
        let mut cols = rest.split_whitespace();
        // 0:status 1:link 2:level(dBm)
        let level_raw = cols.nth(2)?;
        let level_f: f32 = level_raw.trim_end_matches('.').parse().ok()?;
        return Some(level_f.round() as i32);
    }
    None
}

fn query_wifi_ssid(iface: &str, iwgetid: Option<&str>, iw: Option<&str>) -> Option<String> {
    if let Some(bin) = iwgetid {
        if let Ok(out) = run_command_timeout(bin, &["-r", iface], Duration::from_secs(1), 256) {
            if out.status_code == Some(0) {
                let ssid = out.stdout.trim();
                if !ssid.is_empty() {
                    return Some(ssid.to_string());
                }
            }
        }
    }
    if let Some(bin) = iw {
        if let Ok(out) =
            run_command_timeout(bin, &["dev", iface, "link"], Duration::from_secs(1), 1024)
        {
            if out.status_code == Some(0) {
                for line in out.stdout.lines() {
                    if let Some(ssid) = line.trim().strip_prefix("SSID:") {
                        let s = ssid.trim();
                        if !s.is_empty() {
                            return Some(s.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_dev_counters() {
        let sample = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo:   1000     10    0    0    0     0          0         0    2000     20    0    0    0     0       0          0
 wlan0: 339668655  366949    0 39661    0     0          0     61652 12822541  122357    0    0    0     0       0          0
";
        let rows = parse_proc_net_dev(sample);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], ("wlan0".to_string(), 339668655, 12822541));
    }

    #[test]
    fn parses_proc_net_wireless_signal() {
        let sample = "\
Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlan0: 0000   70.  -27.  -256        0      0      0      6      0        0
";
        assert_eq!(parse_wireless_dbm(sample, "wlan0"), Some(-27));
        assert_eq!(parse_wireless_dbm(sample, "eth0"), None);
    }
}
