<p align="center">
  <img src="assets/icon.svg" alt="Sentinel logo" width="120">
</p>

# Sentinel

A lightweight, extensible always-on terminal command centre for Linux systems: hardware health, network & SSH access, storage, installed services, attached peripherals, and AI tool usage quotas in a single calm TUI designed for a permanent `tmux` pane.

<p align="center">
  <img src="assets/screenshot.png" alt="Sentinel dashboard screenshot" width="900">
</p>

## Features

- **Low-overhead native Rust binary**: direct `/proc` and `/sys` parsing, Unix socket Tailscale LocalAPI, fixed-size ring buffers, zero busy-waiting, ~3.5 MB RSS (`120x36`, flat in 10-minute soak; ~5.3 MB at `200x60`), and ~0.66% steady-state self CPU at 2s updates (defaults tuned to `3s` fast/render and `15s` medium for <0.5% single-core self CPU; external `agy`/`grok` CLIs run every `300s`).
- **Layered, extensible architecture**:
  1. **Core system collectors** (`SystemCollector`): CPU, per-core usage, temperature, frequency/governor, undervoltage/throttling, fan/cooling, power draw & battery status, memory, swap, top processes, mounts, disk I/O, block devices, network interface/Wi-Fi/throughput, SSH sessions, and attached peripherals.
  2. **Service integrations** (`ServiceIntegration`): Tailscale, Pi-hole, Syncthing, Docker, plus systemd failed-unit and reboot-required monitoring. Optional tools auto-detect without clutter when absent.
  3. **AI usage providers** (`AiQuotaProvider`): Antigravity (`agy usage --json`) and Grok Build (`grok usage --json`), normalized into a common quota model (`provider`, `model group`, `window`, `used/limit/remaining`, `% used`, `reset time + countdown`, `health/staleness`).
  4. **Responsive TUI**: Calm dark theme, green/amber/red thresholds, truecolor/256/basic fallback, Unicode & ASCII modes, two-tone progress bars, lightweight 1-second diffed header clock tick (while collectors stay on their configured intervals), and automatic multi-column to stacked layout across wide, `80x24`, and small panes.

## Building and Installing

Sentinel requires no `sudo` to build or install.

```bash
git clone git@github.com:jx-zheng/sentinel.git ~/dev/sentinel
cd ~/dev/sentinel
./scripts/install.sh
```

`install.sh` builds a stripped LTO release binary (`cargo build --release -j 2`), installs it to `~/.local/bin/sentinel`, and seeds `~/.config/sentinel/config.toml` if not already present.

### Running Manually

```bash
sentinel                    # Start TUI
sentinel --ascii            # Force ASCII borders and bars
sentinel --color 256        # Force 256-color palette (auto | truecolor | 256 | basic)
sentinel --config path.toml # Use explicit config file
sentinel --once             # Collect one snapshot, print summary, and exit
```

### Keyboard Controls

- `q` / `Ctrl+C`: Quit
- `r`: Force immediate refresh of all tiers (including AI quotas)
- `p`: Pause / resume background collection
- `?` / `Esc`: Toggle / close help overlay

## Running in `tmux`

Use the included launcher script to attach to or start a `sentinel` session:

```bash
./scripts/launch.sh
```

Or manage it directly (with `window-size latest` so attaching from a larger terminal automatically fills the full pane):

```bash
tmux new-session -d -s sentinel ~/.local/bin/sentinel
tmux set-window-option -t sentinel window-size latest
tmux attach -t sentinel
```

### Auto-starting `sentinel` in `tmux`

Add a `@reboot` cron entry (`crontab -e`) so the detached `sentinel` session starts automatically on boot:

```cron
@reboot /usr/bin/tmux new-session -d -s sentinel $HOME/.local/bin/sentinel && /usr/bin/tmux set-window-option -t sentinel window-size latest
```

Or enable a user systemd service (`~/.config/systemd/user/sentinel.service`) if `systemd --user` linger is enabled:

```ini
[Unit]
Description=Sentinel Terminal Dashboard (tmux)

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/tmux new-session -d -s sentinel %h/.local/bin/sentinel
ExecStartPost=/usr/bin/tmux set-window-option -t sentinel window-size latest
ExecStop=/usr/bin/tmux kill-session -t sentinel

[Install]
WantedBy=default.target
```

## Configuration

Config discovery order:
1. `--config <PATH>`
2. `$XDG_CONFIG_HOME/sentinel/config.toml`
3. `~/.config/sentinel/config.toml`
4. `./sentinel.toml`
5. Built-in defaults

See [config/sentinel.example.toml](config/sentinel.example.toml) for all options. Secrets must never be committed; use environment variables (`api_key_env`) or a `chmod 0600` local file (`secret_file`). Sentinel rejects secret files readable by group or others.

## Architecture

```
src/
├── main.rs                    # CLI parsing, terminal lifecycle, event loop
├── config.rs                  # TOML config, discovery, safe secret loader
├── model/mod.rs               # Normalized Snapshot, RingBuf<T, N>, CollectorHealth
├── collectors/
│   ├── mod.rs                 # Traits + 4-tier non-blocking scheduler
│   ├── cmd.rs                 # Bounded, timeout-enforced subprocess runner (no shell)
│   ├── system/                # Core Linux /proc & /sys collectors
│   ├── services/              # Bolted-on tool integrations (Tailscale, Pi-hole, etc.)
│   └── ai/                    # AI quota providers (Antigravity, Grok Build)
└── ui/
    ├── theme.rs               # Calm dark palette & color-depth fallback
    ├── format.rs              # Bytes, rates, uptimes, reset countdowns
    ├── layout.rs              # Pure responsive layout engine
    └── render.rs              # Data-driven ratatui panel renderers
```

## Extending Sentinel

### 1. Adding a New System Collector

1. Create `src/collectors/system/<name>.rs` implementing `SystemCollector`:
   ```rust
   impl SystemCollector for MyCollector {
       fn name(&self) -> &'static str { "my_collector" }
       fn collect(&mut self, snap: &mut Snapshot) { /* update snap */ }
   }
   ```
2. Export `pub mod <name>;` in `src/collectors/system/mod.rs`.
3. Add any new fields to `Snapshot` in `src/model/mod.rs`.
4. Instantiate and call it in the appropriate tier (`fast`, `medium`, or `slow`) and `collect_once` in `src/collectors/mod.rs`.

### 2. Adding a New Service Integration

1. Create `src/collectors/services/<tool>.rs` implementing `ServiceIntegration`:
   ```rust
   impl ServiceIntegration for MyTool {
       fn name(&self) -> &'static str { "MyTool" }
       fn collect(&mut self, cfg: &Config) -> ServiceStatus { /* return detected: false if absent */ }
   }
   ```
2. Register it in `src/collectors/services/mod.rs` (`default_integrations`).
3. Add an optional `[services.<tool>]` toggle in `src/config.rs` (`IntegrationToggleConfig`).
   The UI automatically renders all `detected == true` services without touching `render.rs`.

### 3. Adding a New AI Usage Provider

1. Create `src/collectors/ai/<provider>.rs` implementing `AiQuotaProvider`:
   ```rust
   impl AiQuotaProvider for MyAiProvider {
       fn name(&self) -> &'static str { "MyProvider" }
       fn interval_secs(&self, cfg: &Config) -> u64 { 60 }
       fn collect(&mut self, cfg: &Config) -> AiProviderQuota { /* normalize into AiModelGroup/AiQuotaWindow */ }
   }
   ```
2. Register it in `src/collectors/ai/mod.rs` (`default_providers`).
3. Add non-secret config + `api_key_env`/`secret_file` fields in `src/config.rs` (`AiProvidersConfig`).
   The UI renders any `AiProviderQuota` automatically, including `Stale` and `Unavailable` states.

## Power Sources and Limitations

Sentinel's `PowerCollector` reads `/sys` directly with zero subprocesses on standard Linux machines (and `vcgencmd pmic_read_adc` on Raspberry Pi 5 when `/dev/vcio` is present), preferring honest `unavailable` reporting over fabricated `0.0W` figures:

- **Battery (`battery`)**: Uses `/sys/class/power_supply/*/power_now` (or `current_now * voltage_now`) only while a system battery is actively `Charging` or `Discharging` (filtering out `scope = Device` peripheral batteries). When plugged into AC with status `Not charging` or `Full`, battery `0.0W` is not reported as whole-system draw.
- **Intel/AMD RAPL (`RAPL pkg`)**: Computes package wattage from `/sys/class/powercap/intel-rapl:*/energy_uj` (`package-0`) deltas across samples, handling counter wraparound and skipping the first sample. On many Linux kernels, `energy_uj` is `0400` (`root`-only) by default; when unreadable, Sentinel falls through silently.
- **Non-battery `hwmon` (`hwmon`)**: Reads `power1_input` / `power1_average` from non-battery/non-AC hwmon devices when available.
- **Raspberry Pi 5 PMIC (`PMIC`)**: When `/dev/vcio` and `vcgencmd` are present, queries `vcgencmd pmic_read_adc` (at most every 3s) and sums matching rail `I * V` pairs; automatically disabled on older Pi models where `pmic_read_adc` is unsupported.
- **Unavailable**: If no active, readable sensor is available, Sentinel displays `Pwr  unavailable`.

## AI Quota Sources and Limitations

- **Antigravity**: Uses `agy usage --json`, which returns exact model groups (`Gemini Models`, `Claude and GPT models`), `remaining_fraction`, and RFC3339 `reset_time` values for `5h` and `weekly` windows. Cached across refreshes and marked `STALE` with the last successful timestamp if `agy` fails.
- **Grok Build**: Uses `grok usage --json` (or `grok-build` / a configured `status_file`). `grok` v2.0.15 `usage --json` currently exposes a single plan-level monthly percentage (`plan`, `period`, `usedPercent`, `resetsAt`) rather than separate Grok vs other-provider pools; if a custom `status_file` provides multiple groups, Sentinel renders all of them. If neither CLI nor `status_file` is present, it displays `quota source unavailable` without fabricating numbers.

## Troubleshooting

- **Colors look washed out in `tmux`**: Ensure `TERM=tmux-256color` or `COLORTERM=truecolor`, or pass `--color 256` / `--color basic`.
- **Box borders misaligned over SSH**: Pass `--ascii` or set `ascii_mode = true` in `config.toml`.
- **Undervoltage/throttling**: Sentinel reads `/sys/class/hwmon/*/in0_lcrit_alarm` (`rpi_volt`) without `sudo`; `vcgencmd` is only used if `/dev/vcio` is readable by the current user.
