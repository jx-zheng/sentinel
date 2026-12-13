use crate::config::Config;
use crate::model::{CollectorHealth, Snapshot};
use crate::ui::format::{
    format_bytes, format_rate, format_reset_time, format_uptime, render_bar_parts, truncate_str,
};
use crate::ui::layout::compute_layout;
use crate::ui::theme::Theme;
use chrono::{Local, Utc};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Sparkline, Wrap};
use ratatui::Frame;

const NET_GRAPH_MIN_FLOOR_BPS: u64 = 16 * 1024;
const NET_GRAPH_MIN_WIDTH: u16 = 30;
const NET_GRAPH_SCALE_MAX: u64 = 1000;

#[derive(Default)]
pub struct RenderScratch {
    pub cpu_raw: Vec<u16>,
    pub cpu_hist: Vec<u64>,
    pub rx_hist: Vec<u64>,
    pub tx_hist: Vec<u64>,
    pub rx_scaled: Vec<u64>,
    pub tx_scaled: Vec<u64>,
}

pub fn draw_dashboard(
    frame: &mut Frame,
    snap: &Snapshot,
    cfg: &Config,
    theme: &Theme,
    paused: bool,
    show_help: bool,
    scratch: &mut RenderScratch,
) {
    let area = frame.area();
    let layout = compute_layout(area, &cfg.panels);

    if layout.header.height > 0 && layout.header.width > 0 {
        render_header(frame, layout.header, snap, theme);
    }
    if let Some(r) = layout.system {
        render_system(
            frame,
            r,
            snap,
            cfg,
            theme,
            scratch,
            layout.processes.is_none(),
        );
    }
    if let Some(r) = layout.processes {
        render_processes(frame, r, snap, theme);
    }
    if let Some(r) = layout.network_access {
        render_network_access(frame, r, snap, cfg, theme, scratch);
    }
    if let Some(r) = layout.network {
        render_network(frame, r, snap, theme, scratch);
    }
    if let Some(r) = layout.access {
        render_access(frame, r, snap, theme);
    }
    if let Some(r) = layout.storage {
        render_storage(frame, r, snap, cfg, theme);
    }
    if let Some(r) = layout.ai_quotas {
        render_ai_quotas(frame, r, snap, theme);
    }
    if let Some(r) = layout.services_periph {
        render_services_peripherals(frame, r, snap, cfg, theme);
    }
    if let Some(r) = layout.services {
        render_services(frame, r, snap, theme);
    }
    if let Some(r) = layout.peripherals {
        render_peripherals(frame, r, snap, theme);
    }
    if layout.footer.height > 0 && layout.footer.width > 0 {
        render_footer(frame, layout.footer, snap, paused, theme);
    }
    if show_help {
        render_help_modal(frame, area, theme);
    }
}

fn panel_block<'a>(title: &'a str, theme: &Theme) -> Block<'a> {
    Block::default()
        .title(Span::styled(format!(" {} ", title), theme.title_style()))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(theme.border_style())
}

fn push_bar_spans(
    spans: &mut Vec<Span<'_>>,
    pct: f32,
    width: usize,
    fill_color: ratatui::style::Color,
    theme: &Theme,
) {
    let (filled, empty) = render_bar_parts(pct, width, theme.ascii);
    if !filled.is_empty() {
        spans.push(Span::styled(filled, Style::default().fg(fill_color)));
    }
    if !empty.is_empty() {
        spans.push(Span::styled(empty, theme.muted_style()));
    }
}

fn render_header(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let now = Local::now();
    let time_str = now.format("%Y-%m-%d %H:%M:%S %Z").to_string();
    let model_str = snap
        .host
        .model
        .as_deref()
        .map(|m| format!(" · {}", m))
        .unwrap_or_default();

    let line1 = Line::from(vec![
        Span::styled(
            " SENTINEL ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(&snap.host.hostname, theme.title_style()),
        Span::styled(model_str, theme.muted_style()),
        Span::styled(format!("  │  {}", time_str), theme.text_style()),
    ]);

    let line2 = Line::from(vec![
        Span::styled(
            format!(
                " {} · {} ({})",
                snap.host.os_name, snap.host.kernel, snap.host.arch
            ),
            theme.muted_style(),
        ),
        Span::styled(
            format!(
                "  │  up {}  │  load {:.2} {:.2} {:.2}",
                format_uptime(snap.host.uptime_secs),
                snap.host.load_1,
                snap.host.load_5,
                snap.host.load_15
            ),
            theme.text_style(),
        ),
    ]);

    let para = Paragraph::new(vec![line1, line2]).wrap(Wrap { trim: true });
    frame.render_widget(para, area);
}

fn render_system(
    frame: &mut Frame,
    area: Rect,
    snap: &Snapshot,
    cfg: &Config,
    theme: &Theme,
    scratch: &mut RenderScratch,
    show_inline_procs: bool,
) {
    let block = panel_block("System", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let bar_w = (inner.width as usize / 3).clamp(8, 36);
    let mut lines: Vec<Line> = Vec::new();

    // CPU overall + temp + freq
    let cpu_color = theme.threshold_color(
        snap.cpu.total_pct,
        cfg.thresholds.cpu_warn,
        cfg.thresholds.cpu_crit,
    );
    let mut cpu_spans = vec![Span::styled("CPU  ", theme.muted_style())];
    push_bar_spans(&mut cpu_spans, snap.cpu.total_pct, bar_w, cpu_color, theme);
    cpu_spans.push(Span::styled(
        format!(" {:5.1}%", snap.cpu.total_pct),
        Style::default().fg(cpu_color).add_modifier(Modifier::BOLD),
    ));
    if let Some(temp) = snap.cpu.temp_c {
        let tc = theme.threshold_color(temp, cfg.thresholds.temp_warn, cfg.thresholds.temp_crit);
        cpu_spans.push(Span::styled(
            format!("  {:.1}°C", temp),
            Style::default().fg(tc),
        ));
    }
    if !show_inline_procs {
        if let Some(mhz) = snap.cpu.freq_mhz {
            let max_str = snap
                .cpu
                .max_freq_mhz
                .map(|m| format!("/{}MHz", m))
                .unwrap_or_else(|| "MHz".to_string());
            let gov = snap.cpu.governor.as_deref().unwrap_or("");
            cpu_spans.push(Span::styled(
                format!("  {}{} {}", mhz, max_str, gov),
                theme.muted_style(),
            ));
        }
    }
    lines.push(Line::from(cpu_spans));

    // Per-core: individual bars in tall panels, compact inline otherwise
    if inner.height >= 14 && inner.width >= 44 && !snap.cpu.per_core_pct.is_empty() {
        let core_bar_w = (inner.width as usize / 4).clamp(6, 20);
        for (i, &pct) in snap.cpu.per_core_pct.iter().take(8).enumerate() {
            let cc = theme.threshold_color(pct, cfg.thresholds.cpu_warn, cfg.thresholds.cpu_crit);
            let mut row = vec![Span::styled(format!("C{:<2}  ", i), theme.muted_style())];
            push_bar_spans(&mut row, pct, core_bar_w, cc, theme);
            row.push(Span::styled(format!(" {:>4.1}%", pct), Style::default().fg(cc)));
            lines.push(Line::from(row));
        }
    } else {
        let mut core_spans = vec![Span::styled("Core ", theme.muted_style())];
        for (i, &pct) in snap.cpu.per_core_pct.iter().take(8).enumerate() {
            let cc = theme.threshold_color(pct, cfg.thresholds.cpu_warn, cfg.thresholds.cpu_crit);
            core_spans.push(Span::styled(
                format!("{}:{:>2.0}% ", i, pct),
                Style::default().fg(cc),
            ));
        }
        if let Some(mhz) = snap.cpu.freq_mhz {
            let gov = snap.cpu.governor.as_deref().unwrap_or("");
            core_spans.push(Span::styled(
                format!("{}MHz {}", mhz, gov),
                theme.muted_style(),
            ));
        }
        lines.push(Line::from(core_spans));
    }

    // Power draw / throttling / fan line
    {
        let mut hw_spans = vec![Span::styled("Pwr  ", theme.muted_style())];
        if let Some(ref th) = snap.cpu.throttled_summary {
            let tc = if snap.cpu.undervoltage == Some(true) || th != "OK" {
                theme.crit
            } else {
                theme.ok
            };
            hw_spans.push(Span::styled(th.as_str(), Style::default().fg(tc)));
            hw_spans.push(Span::styled(" · ", theme.muted_style()));
        }
        match (snap.power.power_watts, snap.power.power_source.as_deref()) {
            (Some(w), Some(src)) => {
                hw_spans.push(Span::styled(format!("{:.1}W ", w), theme.text_style()));
                hw_spans.push(Span::styled(format!("({})", src), theme.muted_style()));
            }
            (Some(w), None) => {
                hw_spans.push(Span::styled(format!("{:.1}W", w), theme.text_style()));
            }
            (None, _) => {
                hw_spans.push(Span::styled("unavailable", theme.muted_style()));
            }
        }
        if let Some(rpm) = snap.cpu.fan_rpm {
            hw_spans.push(Span::styled(
                format!("  Fan: {} RPM", rpm),
                theme.text_style(),
            ));
        } else if let Some(ref cs) = snap.cpu.cooling_state {
            hw_spans.push(Span::styled(format!("  Fan: {}", cs), theme.text_style()));
        }
        lines.push(Line::from(hw_spans));
    }

    // Memory
    let mem_color = theme.threshold_color(
        snap.memory.used_pct,
        cfg.thresholds.mem_warn,
        cfg.thresholds.mem_crit,
    );
    let mut mem_spans = vec![Span::styled("Mem  ", theme.muted_style())];
    push_bar_spans(&mut mem_spans, snap.memory.used_pct, bar_w, mem_color, theme);
    mem_spans.push(Span::styled(
        format!(
            " {:4.0}% ({}/{} · {} avail)",
            snap.memory.used_pct,
            format_bytes(snap.memory.used_bytes),
            format_bytes(snap.memory.total_bytes),
            format_bytes(snap.memory.available_bytes),
        ),
        theme.text_style(),
    ));
    lines.push(Line::from(mem_spans));

    // Swap
    if snap.memory.swap_total_bytes > 0 {
        let sw_color = theme.threshold_color(
            snap.memory.swap_pct,
            cfg.thresholds.mem_warn,
            cfg.thresholds.mem_crit,
        );
        let mut sw_spans = vec![Span::styled("Swap ", theme.muted_style())];
        push_bar_spans(&mut sw_spans, snap.memory.swap_pct, bar_w, sw_color, theme);
        sw_spans.push(Span::styled(
            format!(
                " {:4.0}% ({}/{})",
                snap.memory.swap_pct,
                format_bytes(snap.memory.swap_used_bytes),
                format_bytes(snap.memory.swap_total_bytes),
            ),
            theme.muted_style(),
        ));
        lines.push(Line::from(sw_spans));
    } else {
        lines.push(Line::from(vec![
            Span::styled("Swap ", theme.muted_style()),
            Span::styled("none configured", theme.muted_style()),
        ]));
    }

    // Battery status (plain state display; power draw shown on Pwr line above)
    if let Some(pct) = snap.power.battery_pct {
        let status = snap.power.battery_status.as_deref();
        let bat_color = if status == Some("Charging") {
            theme.accent
        } else if pct < 15 {
            theme.crit
        } else if pct < 35 {
            theme.warn
        } else {
            theme.ok
        };
        let mut meta: Vec<&str> = Vec::new();
        if let Some(st) = status {
            meta.push(st);
        }
        if snap.power.ac_online == Some(true) && status != Some("Charging") {
            meta.push("AC");
        }
        let mut bat_spans = vec![Span::styled("Bat  ", theme.muted_style())];
        push_bar_spans(&mut bat_spans, pct as f32, bar_w, bat_color, theme);
        bat_spans.push(Span::styled(
            format!(" {:3}%", pct),
            Style::default().fg(bat_color).add_modifier(Modifier::BOLD),
        ));
        if !meta.is_empty() {
            bat_spans.push(Span::styled(
                format!(" ({})", meta.join(" · ")),
                theme.muted_style(),
            ));
        }
        lines.push(Line::from(bat_spans));
    }

    // Sparkline height scales with available vertical room
    let spark_h: u16 = if !show_inline_procs {
        let avail = inner.height.saturating_sub(lines.len() as u16);
        avail.clamp(0, 5)
    } else if inner.height >= lines.len() as u16 + 5 {
        2
    } else {
        0
    };
    let text_h = inner.height.saturating_sub(spark_h);

    if show_inline_procs {
        let rem_lines = text_h as usize - lines.len().min(text_h as usize);
        if rem_lines >= 2 && !snap.processes.top_cpu.is_empty() {
            let col_w = (inner.width as usize).saturating_sub(3) / 2;
            let name_w = col_w.saturating_sub(7).clamp(6, 22);
            let left_hdr = truncate_str(
                &format!("Top CPU ({} procs)", snap.processes.total_count),
                col_w,
            );
            lines.push(Line::from(vec![
                Span::styled(format!("{:<w$}", left_hdr, w = col_w), theme.muted_style()),
                Span::styled(" │ ", theme.border_style()),
                Span::styled("Top Memory", theme.muted_style()),
            ]));
            let rows = (rem_lines - 1).min(snap.processes.top_cpu.len());
            for i in 0..rows {
                let c = &snap.processes.top_cpu[i];
                let m = snap.processes.top_mem.get(i);
                let left = format!(
                    "{:<nw$} {:>5.1}%",
                    truncate_str(&c.name, name_w),
                    c.cpu_pct,
                    nw = name_w
                );
                let right = if let Some(me) = m {
                    format!(
                        "{:<nw$} {:>5}",
                        truncate_str(&me.name, name_w),
                        format_bytes(me.rss_bytes),
                        nw = name_w
                    )
                } else {
                    String::new()
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{:<w$}", left, w = col_w), theme.text_style()),
                    Span::styled(" │ ", theme.border_style()),
                    Span::styled(right, theme.muted_style()),
                ]));
            }
        }
    }

    let text_area = Rect::new(inner.x, inner.y, inner.width, text_h);
    frame.render_widget(Paragraph::new(lines), text_area);

    if spark_h > 0 {
        snap.cpu.history.copy_to(&mut scratch.cpu_raw);
        scratch.cpu_hist.clear();
        let max_pts = inner.width as usize;
        let skip = scratch.cpu_raw.len().saturating_sub(max_pts);
        scratch
            .cpu_hist
            .extend(scratch.cpu_raw.iter().skip(skip).map(|&v| v as u64));
        let spark_area = Rect::new(inner.x, inner.y + text_h, inner.width, spark_h);
        let spark = Sparkline::default()
            .data(&scratch.cpu_hist)
            .max(1000)
            .style(Style::default().fg(theme.accent));
        frame.render_widget(spark, spark_area);
    }
}

fn render_processes(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let title = format!("Processes ({} total)", snap.processes.total_count);
    let block = Block::default()
        .title(Span::styled(format!(" {} ", title), theme.title_style()))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(theme.border_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 24 {
        return;
    }

    let max_rows = (inner.height as usize).saturating_sub(1);
    let col_w = (inner.width as usize).saturating_sub(3) / 2;
    let name_w = col_w.saturating_sub(14).clamp(8, 22);

    let mut lines = Vec::with_capacity(max_rows + 1);
    lines.push(Line::from(vec![
        Span::styled(
            format!("{:<w$}", "Top CPU (PID Name CPU%)", w = col_w),
            theme.muted_style(),
        ),
        Span::styled(" │ ", theme.border_style()),
        Span::styled("Top Memory (PID Name RSS)", theme.muted_style()),
    ]));

    let rows = max_rows.min(
        snap.processes
            .top_cpu
            .len()
            .max(snap.processes.top_mem.len()),
    );
    for i in 0..rows {
        let left = if let Some(c) = snap.processes.top_cpu.get(i) {
            format!(
                "{:>5} {:<nw$} {:>5.1}%",
                c.pid,
                truncate_str(&c.name, name_w),
                c.cpu_pct,
                nw = name_w
            )
        } else {
            String::new()
        };
        let right = if let Some(m) = snap.processes.top_mem.get(i) {
            format!(
                "{:>5} {:<nw$} {:>5}",
                m.pid,
                truncate_str(&m.name, name_w),
                format_bytes(m.rss_bytes),
                nw = name_w
            )
        } else {
            String::new()
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{:<w$}", left, w = col_w), theme.text_style()),
            Span::styled(" │ ", theme.border_style()),
            Span::styled(right, theme.text_style()),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn push_network_header<'a>(
    lines: &mut Vec<Line<'a>>,
    snap: &'a Snapshot,
    theme: &Theme,
    show_tot: bool,
    show_ifaces: bool,
) {
    let iface = snap.network.primary_iface.as_deref().unwrap_or("none");
    let ip = snap.network.primary_ip.as_deref().unwrap_or("no IP");
    let state_color = if snap.network.link_state == "up" {
        theme.ok
    } else {
        theme.warn
    };
    let mut net_meta = Vec::new();
    if let Some(spd) = snap.network.link_speed_mbps {
        net_meta.push(format!("{}Mb/s", spd));
    }
    if let Some(ref ssid) = snap.network.wifi_ssid {
        net_meta.push(format!("WiFi:{}", ssid));
    }
    if let Some(dbm) = snap.network.wifi_signal_dbm {
        net_meta.push(format!("{}dBm", dbm));
    }
    let meta_str = if net_meta.is_empty() {
        String::new()
    } else {
        format!(" ({})", net_meta.join(" "))
    };

    let mut iface_spans = vec![
        Span::styled(format!("{} ", iface), theme.title_style()),
        Span::styled(&snap.network.link_state, Style::default().fg(state_color)),
        Span::styled(format!(" · {}{}", ip, meta_str), theme.text_style()),
    ];
    if show_tot {
        iface_spans.push(Span::styled(
            format!(
                " · tot {}/{}",
                format_bytes(snap.network.rx_total_bytes),
                format_bytes(snap.network.tx_total_bytes)
            ),
            theme.muted_style(),
        ));
    }
    lines.push(Line::from(iface_spans));

    if show_ifaces && !snap.network.secondary_ips.is_empty() {
        let sec: Vec<String> = snap
            .network
            .secondary_ips
            .iter()
            .take(4)
            .map(|(ifn, addr)| format!("{}: {}", ifn, addr))
            .collect();
        lines.push(Line::from(vec![
            Span::styled("Ifaces ", theme.muted_style()),
            Span::styled(sec.join(" · "), theme.muted_style()),
        ]));
    }
}

fn compact_rates_line<'a>(snap: &'a Snapshot, peak: u64, theme: &Theme) -> Line<'a> {
    Line::from(vec![
        Span::styled("RX ", Style::default().fg(theme.ok)),
        Span::styled(format_rate(snap.network.rx_bps), theme.text_style()),
        Span::styled(" TX ", Style::default().fg(theme.accent)),
        Span::styled(format_rate(snap.network.tx_bps), theme.text_style()),
        Span::styled(format!(" peak {}", format_rate(peak)), theme.muted_style()),
    ])
}

fn push_access_lines<'a>(
    lines: &mut Vec<Line<'a>>,
    snap: &'a Snapshot,
    theme: &Theme,
    max_sessions: usize,
) {
    let users = if snap.access.logged_in_users.is_empty() {
        "none".to_string()
    } else {
        snap.access.logged_in_users.join(", ")
    };
    let mut acc_spans = vec![
        Span::styled("SSH ", theme.muted_style()),
        Span::styled(
            format!("{} active", snap.access.ssh_session_count),
            if snap.access.ssh_session_count > 0 {
                Style::default().fg(theme.ok)
            } else {
                theme.muted_style()
            },
        ),
        Span::styled(format!(" · users: {}", users), theme.text_style()),
    ];
    if let Some(fails) = snap.access.failed_ssh_count {
        let fc = if fails > 10 {
            theme.crit
        } else if fails > 0 {
            theme.warn
        } else {
            theme.muted
        };
        acc_spans.push(Span::styled(
            format!(" · {} failed", fails),
            Style::default().fg(fc),
        ));
    }
    lines.push(Line::from(acc_spans));

    for s in snap.access.sessions.iter().take(max_sessions) {
        let tag = if s.is_ssh { "ssh" } else { "tty" };
        lines.push(Line::from(vec![
            Span::styled(
                format!("  [{}] {}@{} ", tag, s.user, s.tty),
                theme.muted_style(),
            ),
            Span::styled(s.source.as_deref().unwrap_or("local"), theme.text_style()),
            Span::styled(format!(" ({})", s.login_time), theme.muted_style()),
        ]));
    }
}

/// Resample, lightly smooth, and scale a network rate series into `0..=1000`
/// using `out` as a reusable buffer. Returns `(peak_bps, scale_max_bps)`.
pub fn prepare_net_series(raw: &[u64], width: usize, out: &mut Vec<u64>) -> (u64, u64) {
    out.clear();
    if width == 0 || raw.is_empty() {
        return (0, NET_GRAPH_MIN_FLOOR_BPS);
    }

    let peak = raw.iter().copied().max().unwrap_or(0);
    let scale_max = peak.max(NET_GRAPH_MIN_FLOOR_BPS);

    if raw.len() > width {
        for i in 0..width {
            let start = i * raw.len() / width;
            let end = ((i + 1) * raw.len() / width).max(start + 1).min(raw.len());
            let bucket_max = raw[start..end].iter().copied().max().unwrap_or(0);
            out.push(bucket_max);
        }
    } else {
        let pad = width - raw.len();
        out.resize(pad, 0);
        out.extend_from_slice(raw);
    }

    // Light 3-point in-place smoothing (0.15 / 0.70 / 0.15); keeps isolated zeros flat.
    if out.len() >= 3 {
        let mut prev = out[0];
        for i in 1..(out.len() - 1) {
            let cur = out[i];
            let next = out[i + 1];
            if cur == 0 && (prev == 0 || next == 0) {
                prev = 0;
            } else {
                let smoothed = ((prev as f64 * 0.15) + (cur as f64 * 0.70) + (next as f64 * 0.15))
                    .round() as u64;
                prev = cur;
                out[i] = smoothed.min(scale_max);
            }
        }
    }

    // Soft-knee relative-to-peak scaling so small-but-real traffic is visible while
    // idle noise remains near baseline against the minimum floor.
    let scale_f = scale_max as f64;
    for v in out.iter_mut() {
        if *v == 0 {
            continue;
        }
        let ratio = (*v as f64 / scale_f).clamp(0.0, 1.0);
        let scaled = (ratio.powf(0.7) * NET_GRAPH_SCALE_MAX as f64).round() as u64;
        *v = scaled.clamp(1, NET_GRAPH_SCALE_MAX);
    }

    (peak, scale_max)
}

fn render_net_graphs(
    frame: &mut Frame,
    area: Rect,
    snap: &Snapshot,
    theme: &Theme,
    scratch: &mut RenderScratch,
) {
    if area.width < NET_GRAPH_MIN_WIDTH || area.height < 2 {
        return;
    }

    snap.network.rx_history.copy_to(&mut scratch.rx_hist);
    snap.network.tx_history.copy_to(&mut scratch.tx_hist);

    if area.height >= 4 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        let w = area.width as usize;
        let (rx_peak, rx_scale) = prepare_net_series(&scratch.rx_hist, w, &mut scratch.rx_scaled);
        let (tx_peak, tx_scale) = prepare_net_series(&scratch.tx_hist, w, &mut scratch.tx_scaled);

        render_full_net_row(
            frame,
            rows[0],
            "RX",
            snap.network.rx_bps,
            rx_peak,
            rx_scale,
            &scratch.rx_scaled,
            theme.ok,
            theme,
        );
        render_full_net_row(
            frame,
            rows[1],
            "TX",
            snap.network.tx_bps,
            tx_peak,
            tx_scale,
            &scratch.tx_scaled,
            theme.accent,
            theme,
        );
    } else {
        // Compact 2-row mode: 1 row for RX, 1 row for TX
        let rx_row = Rect::new(area.x, area.y, area.width, 1);
        let tx_row = Rect::new(area.x, area.y + 1, area.width, 1);
        render_compact_net_row(
            frame,
            rx_row,
            "RX",
            snap.network.rx_bps,
            &scratch.rx_hist,
            &mut scratch.rx_scaled,
            theme.ok,
            theme,
        );
        render_compact_net_row(
            frame,
            tx_row,
            "TX",
            snap.network.tx_bps,
            &scratch.tx_hist,
            &mut scratch.tx_scaled,
            theme.accent,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_full_net_row(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    cur_bps: u64,
    peak_bps: u64,
    scale_bps: u64,
    data: &[u64],
    color: ratatui::style::Color,
    theme: &Theme,
) {
    if area.height == 0 {
        return;
    }
    if area.height >= 2 {
        let mut spans = vec![
            Span::styled(format!("{} ", label), Style::default().fg(color)),
            Span::styled(format_rate(cur_bps), theme.text_style()),
            Span::styled(format!(" · peak {}", format_rate(peak_bps)), theme.muted_style()),
        ];
        if scale_bps != peak_bps {
            spans.push(Span::styled(
                format!(" (scale {})", format_rate(scale_bps)),
                theme.muted_style(),
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(area.x, area.y, area.width, 1),
        );
        frame.render_widget(
            Sparkline::default()
                .data(data)
                .max(NET_GRAPH_SCALE_MAX)
                .style(Style::default().fg(color)),
            Rect::new(area.x, area.y + 1, area.width, area.height - 1),
        );
    } else {
        frame.render_widget(
            Sparkline::default()
                .data(data)
                .max(NET_GRAPH_SCALE_MAX)
                .style(Style::default().fg(color)),
            area,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_compact_net_row(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    cur_bps: u64,
    raw: &[u64],
    scaled_buf: &mut Vec<u64>,
    color: ratatui::style::Color,
    theme: &Theme,
) {
    let raw_peak = raw.iter().copied().max().unwrap_or(0);
    let cur_str = format_rate(cur_bps);
    let cur_padded = format!("{:<7} ", cur_str);
    let right_lbl = if area.width >= 48 {
        format!(" peak {}", format_rate(raw_peak))
    } else {
        format!(" pk {}", format_rate(raw_peak))
    };
    let lw = (label.chars().count() + 1 + cur_padded.chars().count()) as u16;
    let rw = right_lbl.chars().count() as u16;
    if area.width <= lw + rw + 4 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{} ", label), Style::default().fg(color)),
                Span::styled(cur_str, theme.text_style()),
                Span::styled(right_lbl, theme.muted_style()),
            ])),
            area,
        );
        return;
    }
    let spark_w = area.width - lw - rw;
    prepare_net_series(raw, spark_w as usize, scaled_buf);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!("{} ", label), Style::default().fg(color)),
            Span::styled(cur_padded, theme.text_style()),
        ])),
        Rect::new(area.x, area.y, lw, 1),
    );
    frame.render_widget(
        Sparkline::default()
            .data(scaled_buf.as_slice())
            .max(NET_GRAPH_SCALE_MAX)
            .style(Style::default().fg(color)),
        Rect::new(area.x + lw, area.y, spark_w, 1),
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(right_lbl, theme.muted_style()))),
        Rect::new(area.x + lw + spark_w, area.y, rw, 1),
    );
}

fn net_combined_peak(snap: &Snapshot, scratch: &mut RenderScratch) -> u64 {
    snap.network.rx_history.copy_to(&mut scratch.rx_hist);
    snap.network.tx_history.copy_to(&mut scratch.tx_hist);
    scratch
        .rx_hist
        .iter()
        .chain(scratch.tx_hist.iter())
        .copied()
        .max()
        .unwrap_or(0)
}

fn render_network(
    frame: &mut Frame,
    area: Rect,
    snap: &Snapshot,
    theme: &Theme,
    scratch: &mut RenderScratch,
) {
    let block = panel_block("Network", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let mut lines = Vec::new();
    push_network_header(&mut lines, snap, theme, inner.width >= 50, true);

    let rem = inner.height.saturating_sub(lines.len() as u16);
    let graph_h = if inner.width >= NET_GRAPH_MIN_WIDTH && rem >= 4 {
        rem.min(4)
    } else if inner.width >= NET_GRAPH_MIN_WIDTH && rem >= 2 {
        2
    } else {
        0
    };

    if graph_h == 0 {
        let peak = net_combined_peak(snap, scratch);
        lines.push(compact_rates_line(snap, peak, theme));
    }

    let hdr_h = (lines.len() as u16).min(inner.height);
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(inner.x, inner.y, inner.width, hdr_h),
    );

    if graph_h > 0 {
        render_net_graphs(
            frame,
            Rect::new(inner.x, inner.y + hdr_h, inner.width, graph_h),
            snap,
            theme,
            scratch,
        );
    }
}

fn render_access(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let block = panel_block("Access", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let mut lines = Vec::new();
    let max_sessions = (inner.height as usize).saturating_sub(1);
    push_access_lines(&mut lines, snap, theme, max_sessions);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_network_access(
    frame: &mut Frame,
    area: Rect,
    snap: &Snapshot,
    cfg: &Config,
    theme: &Theme,
    scratch: &mut RenderScratch,
) {
    let title = match (cfg.panels.network, cfg.panels.access) {
        (true, true) => "Network & Access",
        (true, false) => "Network",
        (false, true) => "Access",
        (false, false) => return,
    };
    let block = panel_block(title, theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let mut y = inner.y;
    let mut rem_h = inner.height;

    if cfg.panels.network && rem_h > 0 {
        let mut net_hdr = Vec::new();
        push_network_header(
            &mut net_hdr,
            snap,
            theme,
            inner.width >= 54,
            inner.width >= 60 && rem_h >= 6,
        );
        let min_h_for_graph = net_hdr.len() as u16 + 2 + u16::from(cfg.panels.access);
        let show_graph =
            inner.width >= NET_GRAPH_MIN_WIDTH && rem_h >= min_h_for_graph;

        if !show_graph {
            let peak = net_combined_peak(snap, scratch);
            net_hdr.push(compact_rates_line(snap, peak, theme));
        }

        let hdr_h = (net_hdr.len() as u16).min(rem_h);
        frame.render_widget(
            Paragraph::new(net_hdr),
            Rect::new(inner.x, y, inner.width, hdr_h),
        );
        y += hdr_h;
        rem_h = rem_h.saturating_sub(hdr_h);

        if show_graph && rem_h >= 2 {
            // Compact 2-row RX + TX sparklines directly below the interface line (no gap)
            render_net_graphs(
                frame,
                Rect::new(inner.x, y, inner.width, 2),
                snap,
                theme,
                scratch,
            );
            y += 2;
            rem_h = rem_h.saturating_sub(2);
        }
    }

    if cfg.panels.access && rem_h > 0 {
        let max_ssh = (rem_h as usize).saturating_sub(1).min(4);
        let mut acc_lines = Vec::new();
        push_access_lines(&mut acc_lines, snap, theme, max_ssh);
        frame.render_widget(
            Paragraph::new(acc_lines),
            Rect::new(inner.x, y, inner.width, rem_h),
        );
    }
}

fn render_storage(frame: &mut Frame, area: Rect, snap: &Snapshot, cfg: &Config, theme: &Theme) {
    let block = panel_block("Storage", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let mount_w = if inner.width >= 60 { 18 } else { 12 };
    let bar_w = (inner.width as usize / 4).clamp(6, 24);
    let max_mounts = (inner.height as usize).saturating_sub(2).clamp(1, 8);
    let mut lines = Vec::new();

    for m in snap.storage.mounts.iter().take(max_mounts) {
        let c = theme.threshold_color(
            m.used_pct,
            cfg.thresholds.disk_warn,
            cfg.thresholds.disk_crit,
        );
        let prefix = format!(
            "{:<mw$} ",
            truncate_str(&m.mount_point, mount_w),
            mw = mount_w
        );
        let full_suffix = format!(
            " {:>3.0}% {}/{} ({} free)",
            m.used_pct,
            format_bytes(m.used_bytes),
            format_bytes(m.total_bytes),
            format_bytes(m.free_bytes)
        );
        let suffix = if prefix.chars().count() + bar_w + full_suffix.chars().count()
            <= inner.width as usize
        {
            full_suffix
        } else {
            format!(
                " {:>3.0}% {}/{}",
                m.used_pct,
                format_bytes(m.used_bytes),
                format_bytes(m.total_bytes),
            )
        };
        let mut row = vec![Span::styled(prefix, theme.text_style())];
        push_bar_spans(&mut row, m.used_pct, bar_w, c, theme);
        row.push(Span::styled(suffix, theme.text_style()));
        lines.push(Line::from(row));
    }

    lines.push(Line::from(vec![
        Span::styled("Disk I/O ", theme.muted_style()),
        Span::styled(
            format!(
                "R {}  W {}",
                format_rate(snap.storage.read_bps),
                format_rate(snap.storage.write_bps)
            ),
            theme.text_style(),
        ),
    ]));

    if !snap.storage.block_devices.is_empty() {
        let devs: Vec<String> = snap
            .storage
            .block_devices
            .iter()
            .take(8)
            .map(|d| {
                let mut s = format!("{}({})", d.name, format_bytes(d.size_bytes));
                if let Some(ref smart) = d.smart_health {
                    s.push_str(&format!("[{}]", smart));
                }
                s
            })
            .collect();
        lines.push(Line::from(vec![
            Span::styled("Devices  ", theme.muted_style()),
            Span::styled(devs.join(" "), theme.muted_style()),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_ai_quotas(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let block = panel_block("AI Quotas", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let now_utc = Utc::now();
    let mut lines = Vec::new();
    let show_bars = inner.width >= 52;
    let bar_w = (inner.width as usize / 6).clamp(6, 14);
    let group_w = if inner.width >= 64 { 24 } else { 21 };

    if snap.ai.providers.is_empty() {
        lines.push(Line::from(Span::styled(
            "Collecting AI quota data...",
            theme.muted_style(),
        )));
    }

    for p in &snap.ai.providers {
        let mut hdr = vec![Span::styled(
            format!("{} ", p.provider),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )];
        match &p.health {
            CollectorHealth::Healthy => {
                if let Some(ts) = p.last_updated {
                    hdr.push(Span::styled(
                        format!("({})", ts.format("%H:%M")),
                        theme.muted_style(),
                    ));
                }
            }
            CollectorHealth::Stale(reason) => {
                let ts_str = p
                    .last_updated
                    .map(|t| t.format("%H:%M").to_string())
                    .unwrap_or_else(|| "?".into());
                hdr.push(Span::styled(
                    format!("STALE @ {} ({})", ts_str, truncate_str(reason, 22)),
                    Style::default().fg(theme.warn),
                ));
            }
            CollectorHealth::Unavailable(reason) => {
                hdr.push(Span::styled(reason.as_str(), theme.muted_style()));
            }
        }
        lines.push(Line::from(hdr));

        for g in &p.groups {
            for w in &g.windows {
                let pct_used = w.pct_used().unwrap_or(0.0);
                let c = theme.threshold_color(pct_used as f32, 65.0, 85.0);
                let reset_str = w
                    .reset_at
                    .map(|r| format!(" · {}", format_reset_time(r, now_utc)))
                    .unwrap_or_default();
                let abs_str = match (w.used, w.limit) {
                    (Some(u), Some(l)) if w.unit.as_deref() != Some("%") => {
                        format!(" ({:.0}/{:.0})", u, l)
                    }
                    _ => String::new(),
                };
                let mut spans = vec![Span::styled(
                    format!(
                        "  {:<gw$} [{:<6}] ",
                        truncate_str(&g.name, group_w),
                        w.window_name,
                        gw = group_w
                    ),
                    theme.text_style(),
                )];
                if show_bars {
                    push_bar_spans(&mut spans, pct_used as f32, bar_w, c, theme);
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(
                    format!("{:>3.0}% used{}", pct_used, abs_str),
                    Style::default().fg(c).add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(reset_str, theme.muted_style()));
                lines.push(Line::from(spans));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn push_service_lines<'a>(lines: &mut Vec<Line<'a>>, snap: &'a Snapshot, theme: &Theme) {
    for svc in snap.integrations.services.iter().filter(|s| s.detected) {
        let sc = if svc.active { theme.ok } else { theme.warn };
        let dot = if theme.ascii { "*" } else { "●" };
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", dot), Style::default().fg(sc)),
            Span::styled(format!("{:<10} ", svc.name), theme.text_style()),
            Span::styled(&svc.summary, theme.muted_style()),
        ]));
        for d in &svc.details {
            lines.push(Line::from(Span::styled(
                format!("  {}", d),
                theme.muted_style(),
            )));
        }
    }

    let sys_ok = snap.integrations.failed_units.is_empty();
    let sys_color = if sys_ok { theme.ok } else { theme.crit };
    let sys_msg = if sys_ok {
        "0 failed units".to_string()
    } else {
        format!("failed: {}", snap.integrations.failed_units.join(", "))
    };
    let mut sys_spans = vec![
        Span::styled("systemd    ", theme.muted_style()),
        Span::styled(sys_msg, Style::default().fg(sys_color)),
    ];
    if snap.integrations.reboot_required {
        sys_spans.push(Span::styled(
            " · REBOOT REQ",
            Style::default().fg(theme.warn),
        ));
    }
    lines.push(Line::from(sys_spans));
}

fn push_peripheral_lines<'a>(lines: &mut Vec<Line<'a>>, snap: &'a Snapshot, theme: &Theme) {
    if !snap.peripherals.usb_devices.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("USB        ", theme.muted_style()),
            Span::styled(snap.peripherals.usb_devices.join(", "), theme.text_style()),
        ]));
    }
    if let Some(ref bt) = snap.peripherals.bluetooth_status {
        lines.push(Line::from(vec![
            Span::styled("Bluetooth  ", theme.muted_style()),
            Span::styled(bt, theme.text_style()),
        ]));
    }
    if !snap.peripherals.connected_displays.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("Displays   ", theme.muted_style()),
            Span::styled(
                snap.peripherals.connected_displays.join(", "),
                theme.text_style(),
            ),
        ]));
    }
    if !snap.peripherals.cameras.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("Cameras    ", theme.muted_style()),
            Span::styled(snap.peripherals.cameras.join(", "), theme.text_style()),
        ]));
    }
    if !snap.peripherals.buses.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("Buses      ", theme.muted_style()),
            Span::styled(snap.peripherals.buses.join(" · "), theme.muted_style()),
        ]));
    }
}

fn render_services(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let block = panel_block("Services", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }
    let mut lines = Vec::new();
    push_service_lines(&mut lines, snap, theme);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_peripherals(frame: &mut Frame, area: Rect, snap: &Snapshot, theme: &Theme) {
    let block = panel_block("Peripherals", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }
    let mut lines = Vec::new();
    push_peripheral_lines(&mut lines, snap, theme);
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "No external peripherals detected",
            theme.muted_style(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_services_peripherals(
    frame: &mut Frame,
    area: Rect,
    snap: &Snapshot,
    cfg: &Config,
    theme: &Theme,
) {
    let title = match (cfg.panels.services, cfg.panels.peripherals) {
        (true, true) => "Services & Peripherals",
        (true, false) => "Services",
        (false, true) => "Peripherals",
        (false, false) => return,
    };
    let block = panel_block(title, theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 || inner.width < 16 {
        return;
    }

    let mut lines = Vec::new();
    if cfg.panels.services {
        push_service_lines(&mut lines, snap, theme);
    }
    if cfg.panels.peripherals {
        push_peripheral_lines(&mut lines, snap, theme);
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_footer(frame: &mut Frame, area: Rect, snap: &Snapshot, paused: bool, theme: &Theme) {
    let state = if paused { "PAUSED" } else { "LIVE" };
    let state_color = if paused { theme.warn } else { theme.ok };
    let updated = snap
        .last_render_update
        .map(|t| t.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "--:--:--".to_string());

    let line = Line::from(vec![
        Span::styled(
            format!(" {} ", state),
            Style::default()
                .fg(state_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("updated {}  │  ", updated), theme.muted_style()),
        Span::styled("q", Style::default().fg(theme.accent)),
        Span::styled(" quit  ", theme.muted_style()),
        Span::styled("r", Style::default().fg(theme.accent)),
        Span::styled(" refresh  ", theme.muted_style()),
        Span::styled("p", Style::default().fg(theme.accent)),
        Span::styled(" pause  ", theme.muted_style()),
        Span::styled("?", Style::default().fg(theme.accent)),
        Span::styled(" help", theme.muted_style()),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn render_help_modal(frame: &mut Frame, area: Rect, theme: &Theme) {
    let w = area.width.clamp(24, 54);
    let h = area.height.clamp(7, 12);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let rect = Rect::new(x, y, w, h);

    frame.render_widget(Clear, rect);
    let block = panel_block("Sentinel Help", theme);
    let text = vec![
        Line::from(Span::styled("Keyboard Controls", theme.title_style())),
        Line::from("  q / Ctrl+C   Quit Sentinel"),
        Line::from("  r            Force immediate refresh"),
        Line::from("  p            Pause / resume background updates"),
        Line::from("  ? / Esc      Toggle / close this help"),
        Line::from(""),
        Line::from(Span::styled(
            "Config: ~/.config/sentinel/config.toml",
            theme.muted_style(),
        )),
    ];
    let para = Paragraph::new(text)
        .block(block)
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: true });
    frame.render_widget(para, rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AiModelGroup, AiProviderQuota, AiQuotaWindow, MountEntry, ProcessEntry,
    };
    use chrono::Duration as ChronoDuration;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn sample_snapshot() -> Snapshot {
        let mut snap = Snapshot::default();
        snap.host.hostname = "x250".to_string();
        snap.host.os_name = "Ubuntu 24.04".to_string();
        snap.host.kernel = "6.8.0".to_string();
        snap.host.arch = "x86_64".to_string();
        snap.cpu.total_pct = 18.5;
        snap.cpu.per_core_pct = vec![12.0, 25.0, 10.0, 27.0];
        snap.cpu.temp_c = Some(48.0);
        snap.memory.total_bytes = 8 * 1024 * 1024 * 1024;
        snap.memory.used_bytes = 2 * 1024 * 1024 * 1024;
        snap.memory.available_bytes = 6 * 1024 * 1024 * 1024;
        snap.memory.used_pct = 25.0;
        snap.power.battery_pct = Some(99);
        snap.power.battery_status = Some("Not charging".to_string());
        snap.power.ac_online = Some(true);
        snap.power.power_watts = None;
        snap.processes.total_count = 140;
        snap.processes.top_cpu = vec![ProcessEntry {
            pid: 100,
            name: "sentinel".to_string(),
            cpu_pct: 1.5,
            rss_bytes: 12 * 1024 * 1024,
        }];
        snap.processes.top_mem = vec![ProcessEntry {
            pid: 200,
            name: "node".to_string(),
            cpu_pct: 0.4,
            rss_bytes: 256 * 1024 * 1024,
        }];
        snap.storage.mounts = vec![MountEntry {
            mount_point: "/home/jxzheng/long/mount".to_string(),
            fs_type: "ext4".to_string(),
            total_bytes: 200 * 1024 * 1024 * 1024,
            used_bytes: 80 * 1024 * 1024 * 1024,
            free_bytes: 120 * 1024 * 1024 * 1024,
            used_pct: 40.0,
        }];
        snap.network.primary_iface = Some("wlp3s0".to_string());
        snap.network.primary_ip = Some("192.168.1.50".to_string());
        snap.network.link_state = "up".to_string();
        snap.network.rx_history.push(1024);
        snap.network.rx_history.push(2048);
        snap.ai.providers = vec![AiProviderQuota {
            provider: "Antigravity".to_string(),
            source: "cli".to_string(),
            health: CollectorHealth::Healthy,
            last_updated: Some(Local::now()),
            stale_after_secs: 300,
            groups: vec![AiModelGroup {
                name: "Gemini".to_string(),
                windows: vec![AiQuotaWindow {
                    window_name: "5h".to_string(),
                    label: "5h".to_string(),
                    used: None,
                    limit: None,
                    remaining: None,
                    unit: Some("%".to_string()),
                    pct_remaining: Some(80.0),
                    reset_at: Some(Utc::now() - ChronoDuration::seconds(10)),
                }],
            }],
        }];
        snap
    }

    fn render_to_lines(w: u16, h: u16, snap: &Snapshot) -> Vec<String> {
        let cfg = Config::default();
        let theme = Theme::from_config(cfg.general.color_mode, false);
        let mut scratch = RenderScratch::default();
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| draw_dashboard(f, snap, &cfg, &theme, false, false, &mut scratch))
            .unwrap();
        let buf = terminal.backend().buffer();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn renders_cleanly_at_80x24_and_110x32_without_orphans_or_0w() {
        let snap = sample_snapshot();
        for (w, h) in [(80, 24), (110, 32)] {
            let lines = render_to_lines(w, h, &snap);
            let joined = lines.join("\n");
            assert!(
                joined.contains("unavailable"),
                "expected 'unavailable' at {}x{}\n{}",
                w,
                h,
                joined
            );
            assert!(
                !joined.contains("0.0W"),
                "did not expect fabricated '0.0W' at {}x{}\n{}",
                w,
                h,
                joined
            );
            assert!(
                joined.contains("reset due"),
                "expected 'reset due' at {}x{}\n{}",
                w,
                h,
                joined
            );
            assert!(
                !joined.contains("resets in now"),
                "did not expect 'resets in now' at {}x{}\n{}",
                w,
                h,
                joined
            );
            for line in &lines {
                assert!(
                    !line.trim().starts_with("free)"),
                    "orphaned 'free)' line at {}x{}: {:?}",
                    w,
                    h,
                    line
                );
            }
        }
    }

    #[test]
    fn net_series_keeps_idle_noise_low_and_small_traffic_visible() {
        let mut out = Vec::new();
        let raw = vec![0, 200, 0, 6 * 1024, 16 * 1024];
        let (peak, scale) = prepare_net_series(&raw, 10, &mut out);
        assert_eq!(peak, 16 * 1024);
        assert_eq!(scale, NET_GRAPH_MIN_FLOOR_BPS);
        assert_eq!(out.len(), 10);
        // Leading zero padding stays 0
        assert_eq!(out[0], 0);
        // 200 B/s idle noise stays low (< 15% of 1000)
        assert!(out[6] < 150, "idle noise too high: {}", out[6]);
        // 6 KiB/s real traffic is clearly visible (> 35% of 1000)
        assert!(out[8] > 350, "small traffic too low: {}", out[8]);
    }

    #[test]
    fn net_series_resamples_long_history_preserving_bursts() {
        let mut raw = vec![16 * 1024; 240];
        raw[50] = 512 * 1024;
        let mut out = Vec::new();
        let (peak, scale) = prepare_net_series(&raw, 40, &mut out);
        assert_eq!(peak, 512 * 1024);
        assert_eq!(scale, 512 * 1024);
        assert_eq!(out.len(), 40);
        assert!(out.iter().all(|&v| v > 0), "no sparse zero gaps");
        assert!(out.iter().copied().max().unwrap() >= 700, "burst preserved");
    }

    #[test]
    fn renders_network_rx_tx_across_large_medium_and_small_sizes() {
        let mut snap = sample_snapshot();
        snap.network.rx_bps = 6 * 1024;
        snap.network.tx_bps = 2 * 1024;
        for i in 0..40u64 {
            snap.network.rx_history.push(4 * 1024 + (i % 5) * 2048);
            snap.network.tx_history.push(1024 + (i % 3) * 1024);
        }

        // Large extra-wide: full labelled RX + TX graphs, peak >= 16K so no redundant `(scale ...)`
        let large = render_to_lines(200, 50, &snap).join("\n");
        assert!(large.contains("RX 6K/s · peak"));
        assert!(large.contains("TX 2K/s · peak"));
        assert_eq!(large.matches("RX 6K/s").count(), 1, "no duplicated RX rate");
        assert_eq!(large.matches("TX 2K/s").count(), 1, "no duplicated TX rate");

        // Medium: compact 2-row RX + TX sparklines, no duplicated rates
        for (w, h) in [(120, 36), (80, 24)] {
            let med = render_to_lines(w, h, &snap).join("\n");
            assert_eq!(med.matches("RX 6K/s").count(), 1, "at {}x{}\n{}", w, h, med);
            assert_eq!(med.matches("TX 2K/s").count(), 1, "at {}x{}\n{}", w, h, med);
            assert!(!med.contains("(scale "), "no redundant scale at {}x{}", w, h);
        }

        // Small / Fire-tablet: graph hidden cleanly, compact RX/TX/peak line shown
        for (w, h) in [(56, 16), (30, 18)] {
            let small = render_to_lines(w, h, &snap).join("\n");
            assert!(small.contains("RX 6K/s TX 2K/s peak"), "at {}x{}\n{}", w, h, small);
            assert!(!small.contains("(scale "), "graph should be hidden at {}x{}", w, h);
        }
        let tiny = render_to_lines(40, 12, &snap).join("\n");
        assert!(tiny.contains("System"));
    }
}
