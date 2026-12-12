# Sentinel Implementation Notes

## 1. Architecture Decisions

- **Language & TUI stack**: Native Rust (`edition = 2021`), `ratatui 0.29` + `crossterm 0.28`, `serde` / `serde_json` / `toml`, `chrono`, and `libc`.
- **No heavyweight runtime or regex**: Uses standard OS threads (`std::thread`) + `std::sync::mpsc` + `Condvar` instead of `tokio`, and hand-written parsers instead of `regex`.
- **4-layer separation**:
  1. **Core System Collectors** (`src/collectors/system/`): Inherent Linux `/proc`, `/sys`, `libc::statvfs`, `libc::getifaddrs`, `/sys/bus/usb/devices`, `utmp`-cached `who`, and `/var/log/auth.log` (when readable without `sudo`).
  2. **Service Integrations** (`src/collectors/services/`): Bolted-on tools (`Tailscale` via `/run/tailscale/tailscaled.sock` LocalAPI with CLI fallback, `Pi-hole`, `Syncthing`, `Docker`, plus `systemd` unit/reboot checks). Missing optional tools auto-detect as `detected: false` and are omitted from the UI.
  3. **AI Usage Providers** (`src/collectors/ai/`): Normalized behind `AiQuotaProvider` (`Antigravity`, `Grok Build`). Provider-specific CLI/file/secret logic stays isolated inside each provider.
  4. **Presentation** (`src/ui/`): Consumes normalized `Snapshot` values via a pure responsive layout engine (`compute_layout`) and reusable scratch buffers (`RenderScratch`).

## 2. Collector & Provider Interfaces

Defined in `src/collectors/mod.rs`:
- `SystemCollector`: `fn name(&self) -> &'static str`, `fn collect(&mut self, snap: &mut Snapshot)`.
- `ServiceIntegration`: `fn name(&self) -> &'static str`, `fn collect(&mut self, cfg: &Config) -> ServiceStatus`.
- `AiQuotaProvider`: `fn name(&self) -> &'static str`, `fn interval_secs(&self, cfg: &Config) -> u64`, `fn collect(&mut self, cfg: &Config) -> AiProviderQuota`.

Background scheduling runs across four independent non-blocking tiers (with adaptive `crossterm::event::poll` sleeping until the next render tick):
- **Fast** (default `3s`, UI render `3000ms`): host uptime/load, CPU + temperature + frequency + voltage alarm, memory/swap, network throughput.
- **Medium** (default `15s`): top CPU/memory processes (zero-alloc scan; `/proc/<pid>/comm` read only for top winners), active SSH/logged-in sessions (`utmp`-mtime-cached `who`), mtime-cached `/var/log/auth.log` tail check.
- **Slow** (default `15s`): mounts/disk I/O/block devices, sysfs USB & peripherals, service integrations, `systemd` summary (every 4th slow tick = `60s`, or on `r`).
- **AI** (default `300s`): `Antigravity` and `Grok Build` quota checks with cached last-good fallback and `Stale` / `Unavailable` states.

All external commands run via `run_command_timeout` (`src/collectors/cmd.rs`) without a shell, with bounded stdout/stderr caps and hard kill on timeout.

## 3. Data Sources Used on This Machine

Verified on `rpi` (Raspberry Pi 4 Model B Rev 1.5, `aarch64`, Ubuntu 24.04.5 LTS, kernel `6.8.0-1068-raspi`):
- **Host**: `libc::uname`, `/proc/device-tree/model`, `/etc/os-release`, `/proc/uptime`, `/proc/loadavg`.
- **CPU / Thermal / Power**: `/proc/stat`, `/sys/class/thermal/thermal_zone0/temp` (`cpu-thermal`), `/sys/devices/system/cpu/cpu0/cpufreq/*` (max freq & governor cached 30s), and `/sys/class/hwmon/hwmon1/in0_lcrit_alarm` (`rpi_volt`) for zero-sudo undervoltage detection (`vcgencmd` fails on `/dev/vcio` without root, so `/sys/class/hwmon` is preferred).
- **Memory & Processes**: `/proc/meminfo`, `/proc/<pid>/stat` + `/proc/<pid>/comm` (top 5 CPU + top 5 RSS).
- **Storage**: `/proc/mounts` + `libc::statvfs` (excluding `tmpfs`, `squashfs`, `/snap`, `/run`, etc.), `/proc/diskstats` (whole-disk sectors), `/sys/block/*`.
- **Network**: `/proc/net/dev`, `/proc/net/route`, `libc::getifaddrs`, `/sys/class/net/<iface>/{operstate,speed}` (route/IPs/link cached 10s), `/proc/net/wireless` (`wlan0` dBm).
- **Access**: `who` gated on `/var/run/utmp` mtime/size (0 spawns in steady state) + `/var/log/auth.log` mtime/size-cached tail (readable via `adm` group without `sudo`).
- **Peripherals**: `/sys/bus/usb/devices` (direct sysfs, 0 `lsusb` spawns; `lsusb` retained as fallback), `/sys/class/bluetooth`, `/sys/class/drm/*/status`, `/sys/class/video4linux/video*/name` (filtering SoC codec/ISP nodes), `/dev/{gpiomem,i2c-*,spidev*}`.
- **Integrations**: Tailscale LocalAPI over `/run/tailscale/tailscaled.sock` (0 `tailscale` CLI spawns; example: `node.tailnet.ts.net`, `100.64.0.10`, `1/2 peers`, listing individual peers when `<= 3` peers exist and falling back to summary-only at `>= 4`), `systemctl --failed` + configured units, `/var/run/reboot-required`.
- **AI Quotas**:
  - `agy usage --json` (`/home/jxzheng/.local/bin/agy`), preserving the tool's exact group labels (`"Gemini Models"` and `"Claude and GPT models"`) and `5h` / `weekly` `remaining_fraction` + `reset_time`.
  - `grok usage --json` (`/home/jxzheng/.local/bin/grok` v2.0.15), exposing plan-level monthly usage (`plan`, `period`, `usedPercent`, `resetsAt`, `payAsYouGo.mode`). Note: while `xai-grok-agent-host.cjs` defines `GetCurrentPeriodUsageResponse.PlanUsage.{auto_percent_used, api_percent_used}`, the `grok` v2.0.15 CLI only serializes a single `usedPercent` field (`AudiencePlanUsage`); Sentinel does not read `~/.grok/auth.json` to call private RPCs, and already supports `autoPercentUsed`/`apiPercentUsed` if exposed in a future CLI (or multi-group `status_file` JSON). AI quota bars display `% used` (green `<65%`, amber `65–84%`, red `>=85%`).

## 4. Unavailable Items on This Machine

- **Pi-hole, Syncthing, Docker**: Not installed on this host; auto-detected as absent and omitted from the UI without errors.
- **`vcgencmd`**: `/dev/vcio` requires root permissions; replaced by `/sys/class/hwmon/hwmon1/in0_lcrit_alarm` without `sudo`.
- **Hardware fan & SMART**: No fan `hwmon`/`cooling_device` or SMART-capable SATA/NVMe drive attached (`mmcblk0` only).

## 5. Known Limitations & Tradeoffs

- **CPU target (`<0.5%` of one core)**: On Raspberry Pi 4 idling at 600–700 MHz (`ondemand` governor), Sentinel's own steady-state CPU (`utime + stime`) was reduced from **1.7%** -> **1.1%** -> **0.663%** of one core (`~0.17%` of total 4-core capacity) at 2s live updates (`fast_secs = 2`, `render_interval_ms = 2000`). Defaults were subsequently relaxed to `fast_secs = 3`, `render_interval_ms = 3000`, `medium_secs = 15` to stay under the `<0.5%` single-core target.
- **External `agy` child-process cost**: `agy usage --json` is an external 324 MB binary that takes ~3.5s (`1.91s` CPU time) and ~257 MB transient RSS per invocation. Raising the default AI interval from `60s` to `300s` cuts its amortized CPU impact ~5x to **~0.34%–0.38%** of one core (while Sentinel's non-AI child processes `systemctl` contribute only **~0.035%**).
- **No Wi-Fi SSID tool without root/nl80211**: Neither `iwgetid` nor `iw` is installed on this Pi, so `wlan0` shows IP and `-26 dBm` signal strength without SSID.

## 6. Performance Measurements

### Build, Binary Size & Startup
- Release profile: `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.
- Binary path: `/home/jxzheng/.local/bin/sentinel`
- Binary size (`stat -c %s` / `ls -lh`): **1,099,248 bytes (~1.1 MB)**
- Startup latency (`sentinel --help`): **17 ms**

### Subprocess Profiling (Single Invocation)
Measured with `/usr/bin/time -f "real=%es user=%Us sys=%Ss maxrss=%MKB"`:
- `who`: `0.01s` real, `0.01s` CPU, `1,664 KB` (eliminated in steady state via `utmp` mtime caching)
- `lsusb`: `0.03s` real, `0.03s` CPU, `3,200 KB` (eliminated via `/sys/bus/usb/devices`)
- `tailscale status --json`: `0.04s` real, `0.04s` CPU, `19,072 KB` (eliminated via `/run/tailscale/tailscaled.sock`)
- `systemctl --failed`: `0.03s` real, `0.02s` CPU, `5,632 KB` (runs every 60s)
- `systemctl is-active ...`: `0.02s` real, `0.02s` CPU, `5,504 KB` (runs every 60s)
- `agy usage --json`: `3.51s` real, `1.91s` CPU (`1.32s` user + `0.59s` sys), `257,532 KB` (runs every 300s)

### 10-Minute Live Soak Tests (in detached `tmux` at `120x36`)

Command used for v4 (tracking both Sentinel self CPU and child-process CPU via `/proc/$PID/stat` fields `utime`, `stime`, `cutime`, `cstime`):
```bash
PID=$(tmux list-panes -t sentinel -F "#{pane_pid}")
CLK=$(getconf CLK_TCK)
for i in $(seq 1 21); do
  TS=$(date +%s)
  PS_OUT=$(ps -o rss=,vsz=,%cpu=,cputime=,etime= -p "$PID")
  STAT_VALS=$(awk -F') ' '{split($2, f, " "); print f[12], f[13], f[14], f[15]}' "/proc/$PID/stat")
  echo "$i $TS $PS_OUT $STAT_VALS"
  sleep 30
done
```

- **Baseline soak (v1, `medium_secs=3`, `slow_secs=10`, 200ms poll)**:
  - Duration: `10m 20s` (21 samples)
  - RSS: `3,712 KB` -> `3,868 KB` (~3.78 MB)
  - Self CPU: `1.7%` of one core (`10s` CPU time)
- **Intermediate soak (v2, cached sysfs/netlink/`auth.log`, adaptive `poll`, `medium_secs=5`, `slow_secs=15`)**:
  - Duration: `10m 06s` (21 samples)
  - RSS: `3,436 KB` -> `3,568 KB` (~3.48 MB, flat for final 4 samples)
  - Self CPU: `1.1%` of one core (`7s` CPU time)
- **Final soak (v4, Unix socket Tailscale, sysfs USB, `utmp`-cached `who`, zero-alloc proc scan, `fast_secs=2`, `render_interval_ms=2000`, `medium_secs=10`, `slow_secs=15`, `ai_quota_secs=300`)**:
  - Duration: `10m 02s` wall (`602s`, `etime=10:11`, 21 samples, PID `63955`)
  - RSS: `3,492 KB` (3.41 MB) -> **`3,584 KB` (3.50 MB)**, completely flat across the final 11 samples (`05:10`–`10:11`)
  - **Sentinel self CPU (`utime + stime`)**: `3.99s` / `602s` = **`0.663%` of one core** (`ps` reports `0.6%`; `~0.17%` of 4-core Pi)
  - **Child-process CPU (`cutime + cstime`)**: `2.27s` / `602s` = **`0.377%` of one core** (1 `agy usage --json` run at 5m + periodic `systemctl`)
  - **Combined (self + children) CPU**: `6.26s` / `602s` = **`1.040%` of one core** (`~0.26%` of 4-core Pi)
  - Per-thread `ps -L -o pid,tid,comm,%cpu,cputime,etime -p 63955`:
    - `sentinel` (main UI): `0.1%` (`00:00:01`)
    - `sentinel-fast`: `0.1%` (`00:00:00`)
    - `sentinel-medium`: `0.1%` (`00:00:01`)
    - `sentinel-slow`: `0.1%` (`00:00:00`)
    - `sentinel-ai`: `0.0%` (`00:00:00`)

## 7. Responsive Layout & Multi-Size `tmux` Verification

- **Root cause of earlier small-pane appearance in large terminals**: Detached `tmux new-session -d -s sentinel -x 120 -y 36` pins the window size to `120x36` unless `window-size latest` and `aggressive-resize on` are enabled; attaching from a large Mac terminal then left a `120x36` box in the top-left with dotted `tmux` void outside it. Both `scripts/launch.sh` and `README.md` now configure `window-size latest` + `aggressive-resize on`.
- **4-tier responsive breakpoints** (`src/ui/layout.rs`, `src/ui/render.rs`):
  1. **Extra-wide (`>= 180` cols, `body_h >= 24`)**: 3-column layout (`36% / 32% / 32%`) filling the full width with dedicated `Processes` (top 16 CPU + top 16 Mem side-by-side), `Network` (with secondary IPs and dual RX/TX sparklines), `Access`, `Storage`, `AI Quotas` (with visual progress bars), `Services`, and `Peripherals`, plus per-core mini bars and 240-point sparkline histories.
  2. **Wide (`120..179` cols, `body_h >= 20`)**: 2-column layout (`52% / 48%`).
  3. **Medium (`80..119` cols, `body_h >= 16`)**: Compact 2-column grid (`80x24`+).
  4. **Narrow / Tiny (`< 80` cols or `< 16` body_h)**: Priority-ordered stacked layout.
- **`Event::Resize` handling**: `src/main.rs` calls `terminal.clear()` before redrawing on resize to prevent stale cells.
- **Verified live in `tmux`**: Captured and inspected at `80x24`, `120x36`, `200x60`, and `300x80` with zero overlap or stale cells.
- **Large-pane (`200x60`) 2-minute resource check** (`PID 66287`, binary `1,108,192` bytes):
  - RSS: `5,404 KB` -> **`5,452 KB` (5.32 MB)** (flat across final samples; larger `ratatui` cell buffer + `HISTORY_LEN = 240`)
  - Self CPU (`utime + stime` over `120s`): `1.02s / 120s` = **`0.85%` of one core** (`ps` `0.8%`)
  - Non-AI child CPU: **`0.05%`**

## 8. What Was Tested

- `cargo fmt -- --check`: passed
- `cargo clippy --all-targets -j 2 -- -D warnings`: passed (0 warnings)
- `cargo test -j 2`: **22 / 22 unit tests passed** (including `extra_wide_uses_three_columns_and_full_width` and `layout_never_overlaps_across_sizes` across `40x12`..`300x80`).
- Live `tmux` verification across `80x24`, `120x36`, `200x60`, and `300x80`.
- 10-minute live soak test (v4 at `120x36`) + 2-minute large-pane check (`200x60`).
