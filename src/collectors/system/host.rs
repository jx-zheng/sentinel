use crate::collectors::SystemCollector;
use crate::model::Snapshot;
use std::ffi::CStr;
use std::fs;

pub struct HostCollector {
    hostname: String,
    model: Option<String>,
    os_name: String,
    kernel: String,
    arch: String,
    buf: String,
}

impl HostCollector {
    pub fn new() -> Self {
        let (hostname, kernel, arch) = read_uname();
        let model = read_device_model();
        let os_name = read_os_name();
        Self {
            hostname,
            model,
            os_name,
            kernel,
            arch,
            buf: String::with_capacity(128),
        }
    }
}

impl SystemCollector for HostCollector {
    fn name(&self) -> &'static str {
        "host"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        snap.host.hostname.clone_from(&self.hostname);
        snap.host.model.clone_from(&self.model);
        snap.host.os_name.clone_from(&self.os_name);
        snap.host.kernel.clone_from(&self.kernel);
        snap.host.arch.clone_from(&self.arch);

        self.buf.clear();
        if std::io::Read::read_to_string(
            &mut match fs::File::open("/proc/uptime") {
                Ok(f) => f,
                Err(_) => return,
            },
            &mut self.buf,
        )
        .is_ok()
        {
            if let Some(first) = self.buf.split_whitespace().next() {
                if let Ok(secs) = first.parse::<f64>() {
                    snap.host.uptime_secs = secs as u64;
                }
            }
        }

        self.buf.clear();
        if let Ok(mut f) = fs::File::open("/proc/loadavg") {
            if std::io::Read::read_to_string(&mut f, &mut self.buf).is_ok() {
                let mut parts = self.buf.split_whitespace();
                if let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) {
                    snap.host.load_1 = a.parse().unwrap_or(0.0);
                    snap.host.load_5 = b.parse().unwrap_or(0.0);
                    snap.host.load_15 = c.parse().unwrap_or(0.0);
                }
            }
        }
    }
}

fn read_uname() -> (String, String, String) {
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::uname(&mut uts) };
    if rc != 0 {
        return ("unknown".into(), "unknown".into(), "unknown".into());
    }
    let to_str = |arr: &[libc::c_char]| -> String {
        unsafe { CStr::from_ptr(arr.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    (
        to_str(&uts.nodename),
        to_str(&uts.release),
        to_str(&uts.machine),
    )
}

fn read_device_model() -> Option<String> {
    for path in &[
        "/proc/device-tree/model",
        "/sys/devices/virtual/dmi/id/product_name",
    ] {
        if let Ok(raw) = fs::read_to_string(path) {
            let cleaned = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

fn read_os_name() -> String {
    if let Ok(raw) = fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                return val.trim_matches('"').to_string();
            }
        }
    }
    "Linux".to_string()
}
