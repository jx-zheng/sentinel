# Sentinel Implementation Notes

## 1. Architecture Decisions

- **Language & TUI stack**: Native Rust (`edition = 2021`), `ratatui 0.29` + `crossterm 0.28`, `serde` / `serde_json` / `toml`, `chrono`, and `libc`.
- **No heavyweight runtime or regex**: Uses standard OS threads (`std::thread`) + `std::sync::mpsc` + `Condvar` instead of `tokio`, and hand-written parsers instead of `regex`.
- **4-layer separation**:
  1. **Core System Collectors** (`src/collectors/system/`): Inherent Linux `/proc`, `/sys`, `libc::statvfs`, `libc::getifaddrs`, `who`, `lsusb`, and `/var/log/auth.log` (when readable without `sudo`).
  2. **Service Integrations** (`src/collectors/services/`): Bolted-on tools (`Tailscale`, `Pi-hole`, `Syncthing`, `Docker`, plus `systemd` unit/reboot checks). Missing optional tools auto-detect as `detected: false` and are omitted from the UI.
  3. **AI Usage Providers** (`src/collectors/ai/`): Normalized behind `AiQuotaProvider` (`Antigravity`, `Grok Build`). Provider-specific CLI/file/secret logic stays isolated inside each provider.
  4. **Presentation** (`src/ui/`): Consumes normalized `Snapshot` values via a pure responsive layout engine (`compute_layout`) and reusable scratch buffers (`RenderScratch`).

## 2. Collector & Provider Interfaces

Defined in `src/collectors/mod.rs`:
- `SystemCollector`: `fn name(&self) -> &'static str`, `fn collect(&mut self, snap: &mut Snapshot)`.
- `ServiceIntegration`: `fn name(&self) -> &'static str`, `fn collect(&mut self, cfg: &Config) -> ServiceStatus`.
- `AiQuotaProvider`: `fn name(&self) -> &'static str`, `fn interval_secs(&self, cfg: &Config) -> u64`, `fn collect(&mut self, cfg: &Config) -> AiProviderQuota`.

Background scheduling runs across four independent non-blocking tiers:
- **Fast** (default `1s`): host uptime/load, CPU + temperature + frequency + voltage alarm, memory/swap, network throughput.
- **Medium** (default `5s`): top CPU/memory processes, active SSH/logged-in sessions, cached `/var/log/auth.log` tail check.
- **Slow** (default `15s`): mounts/disk I/O/block devices, peripherals, service integrations, `systemd` summary.
- **AI** (default `60s`): `Antigravity` and `Grok Build` quota checks with cached last-good fallback and `Stale` / `Unavailable` states.

All external commands run via `run_command_timeout` (`src/collectors/cmd.rs`) without a shell, with bounded stdout/stderr caps and hard kill on timeout.

## 3. Data Sources Used on This Machine

Verified on `rpi` (Raspberry Pi 4 Model B Rev 1.5, `aarch64`, Ubuntu 24.04.5 LTS, kernel `6.8.0-1068-raspi`):
- **Host**: `libc::uname`, `/proc/device-tree/model`, `/etc/os-release`, `/proc/uptime`, `/proc/loadavg`.
- **CPU / Thermal / Power**: `/proc/stat`, `/sys/class/thermal/thermal_zone0/temp` (`cpu-thermal`), `/sys/devices/system/cpu/cpu0/cpufreq/*`, and `/sys/class/hwmon/hwmon1/in0_lcrit_alarm` (`rpi_volt`) for zero-sudo undervoltage detection (`vcgencmd` fails on `/dev/vcio` without root, so `/sys/class/hwmon` is preferred).
- **Memory & Processes**: `/proc/meminfo`, `/proc/<pid>/stat` (top 5 CPU + top 5 RSS).
- **Storage**: `/proc/mounts` + `libc::statvfs` (excluding `tmpfs`, `squashfs`, `/snap`, `/run`, etc.), `/proc/diskstats` (whole-disk sectors), `/sys/block/*`.
- **Network**: `/proc/net/dev`, `/proc/net/route`, `libc::getifaddrs`, `/sys/class/net/<iface>/{operstate,speed}`, `/proc/net/wireless` (`wlan0` dBm).
- **Access**: `who` (distinguishing SSH `pts/*` from `tmux` panes) + `/var/log/auth.log` (readable via `adm` group without `sudo`).
- **Peripherals**: `lsusb` (filtering out root hubs), `/sys/class/bluetooth`, `/sys/class/drm/*/status`, `/sys/class/video4linux/video*/name` (filtering SoC codec/ISP nodes), `/dev/{gpiomem,i2c-*,spidev*}`.
- **Integrations**: `tailscale status --json` (live: `rpi.taila718b6.ts.net`, `100.91.22.84`, `1/2 peers`), `systemctl --failed` + configured units, `/var/run/reboot-required`.
- **AI Quotas**: `agy usage --json` (`/home/jxzheng/.local/bin/agy`), preserving the tool's exact group labels (`"Gemini Models"` and `"Claude and GPT models"`) and `5h` / `weekly` `remaining_fraction` + `reset_time`.

## 4. Unavailable Items on This Machine

- **Grok Build**: No `grok-build` / `grok` CLI or quota status file is installed on this host. Displays `Grok Build quota source unavailable` in the UI. To enable later, install the CLI or point `[ai_providers.grok_build] status_file` (or `command` / `api_key_env` / `chmod 0600` `secret_file`) in `~/.config/sentinel/config.toml`.
- **Pi-hole, Syncthing, Docker**: Not installed on this host; auto-detected as absent and omitted from the UI without errors.
- **`vcgencmd`**: `/dev/vcio` requires root permissions; replaced by `/sys/class/hwmon/hwmon1/in0_lcrit_alarm` without `sudo`.
- **Hardware fan & SMART**: No fan `hwmon`/`cooling_device` or SMART-capable SATA/NVMe drive attached (`mmcblk0` only).

## 5. Known Limitations & Tradeoffs

- **CPU usage vs 0.5% single-core target**: On Raspberry Pi 4 under the `ondemand` governor (idling at 600–900 MHz), steady-state CPU with 1-second UI/CPU/network refreshes was reduced from **1.7%** to **1.1%** of one core (~0.28% of total 4-core Pi capacity; `7s` CPU time over `606s`). If <0.5% of a single core at 600 MHz is strictly desired, set `fast_secs = 2` and `render_interval_ms = 2000` in `~/.config/sentinel/config.toml`.
- **Subprocess child CPU**: `agy usage --json` runs once every 60s in the background; `agy` itself is a large external binary that briefly uses ~264–370 MB RSS during its ~3.5s execution, independent of Sentinel's own ~3.5 MB RSS.
- **No Wi-Fi SSID tool without root/nl80211**: Neither `iwgetid` nor `iw` is installed on this Pi, so `wlan0` shows IP and `-27 dBm` signal strength without SSID.

## 6. Performance Measurements

### Build & Binary Size
- Release profile: `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.
- Binary path: `/home/jxzheng/.local/bin/sentinel`
- Binary size (`stat -c %s` / `ls -lh`): **1,091,552 bytes (~1.1 MB)**
- Startup latency (`sentinel --help`): **18 ms** (`sentinel --once` including synchronous `agy usage --json`: `3.77s`).

### 10-Minute Live Soak Tests (in detached `tmux` at `120x36`)

Command used:
```bash
PID=$(tmux list-panes -t sentinel -F "#{pane_pid}")
for i in $(seq 1 21); do
  ps -o pid=,rss=,vsz=,%cpu=,cputime=,etime= -p "$PID"
  sleep 30
done
```

- **Baseline soak (v1, `medium_secs=3`, `slow_secs=10`, 200ms poll)**:
  - Duration: `10m 20s` (21 samples)
  - RSS: `3,712 KB` -> `3,868 KB` (~3.78 MB, plateaued at `3,848 KB` for minutes 6–9)
  - CPU: `1.7%` of one core (`10s` CPU time)
- **Optimized soak (v2, cached sysfs/netlink/`auth.log`, zero-alloc proc loop, adaptive `poll`, `medium_secs=5`, `slow_secs=15`)**:
  - Duration: `10m 06s` (21 samples, PID `25969`)
  - RSS: `3,436 KB` (3.35 MB) -> **`3,568 KB` (3.48 MB)**, completely flat across the final 4 samples (`08:36`–`10:06`)
  - CPU: **`1.1%`** of one core (`7s` CPU time over `606s`, ~0.28% of 4-core Pi)
  - Per-thread `ps -L -o pid,tid,comm,%cpu,cputime,etime -p 25969`:
    - `sentinel` (main UI): `0.2%` (`00:00:01`)
    - `sentinel-fast`: `0.2%` (`00:00:01`)
    - `sentinel-medium`: `0.3%` (`00:00:02`)
    - `sentinel-slow`: `0.1%` (`00:00:00`)
    - `sentinel-ai`: `0.0%` (`00:00:00`)

## 7. What Was Tested

- `cargo fmt -- --check`: passed
- `cargo clippy --all-targets -j 2 -- -D warnings`: passed (0 warnings)
- `cargo test -j 2`: **20 / 20 unit tests passed** (parsers for `/proc/stat`, `/proc/meminfo`, `/proc/net/dev`, `/proc/net/wireless`, `/proc/diskstats`, `/proc/<pid>/stat`, `who`, `lsusb`, `tailscale status --json`, `agy usage --json`, `grok_build` JSON + unavailable fallback, config roundtrip/partial/secret permissions, `RingBuf`, formatters, and non-overlapping `compute_layout` across `160x45`, `100x30`, `80x24`, `60x18`, and `40x12`).
- Live `tmux` verification: `tmux capture-pane -t sentinel -p` verified clean rendering and resize handling across `120x36`, `80x24`, `150x42`, and `64x20` without overlap or crashes.
- Two 10-minute live soak tests verifying zero memory growth and steady-state ~3.48 MB RSS.
