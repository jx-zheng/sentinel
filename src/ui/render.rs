use crate::config::Config;
use crate::model::{CollectorHealth, Snapshot};
use crate::ui::format::{
    format_bytes, format_rate, format_reset_time, format_uptime, render_bar, truncate_str,
};
use crate::ui::layout::compute_layout;
use crate::ui::theme::Theme;
use chrono::{Local, Utc};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Sparkline, Wrap};
use ratatui::Frame;

#[derive(Default)]
pub struct RenderScratch {
    pub cpu_raw: Vec<u16>,
    pub cpu_hist: Vec<u64>,
    pub rx_hist: Vec<u64>,
    pub tx_hist: Vec<u64>,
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
    let cpu_bar = render_bar(snap.cpu.total_pct, bar_w, theme.ascii);
    let mut cpu_spans = vec![
        Span::styled("CPU  ", theme.muted_style()),
        Span::styled(cpu_bar, Style::default().fg(cpu_color)),
        Span::styled(
            format!(" {:5.1}%", snap.cpu.total_pct),
            Style::default().fg(cpu_color).add_modifier(Modifier::BOLD),
        ),
    ];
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
            lines.push(Line::from(vec![
                Span::styled(format!("C{:<2}  ", i), theme.muted_style()),
                Span::styled(
                    render_bar(pct, core_bar_w, theme.ascii),
                    Style::default().fg(cc),
                ),
                Span::styled(format!(" {:>4.1}%", pct), Style::default().fg(cc)),
            ]));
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

    // Optional throttling/fan line
    if snap.cpu.throttled_summary.is_some()
        || snap.cpu.fan_rpm.is_some()
        || snap.cpu.cooling_state.is_some()
    {
        let mut hw_spans = Vec::new();
        if let Some(ref th) = snap.cpu.throttled_summary {
            let tc = if snap.cpu.undervoltage == Some(true) || th != "OK" {
                theme.crit
            } else {
                theme.ok
            };
            hw_spans.push(Span::styled("Pwr  ", theme.muted_style()));
            hw_spans.push(Span::styled(th.as_str(), Style::default().fg(tc)));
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
    let mem_bar = render_bar(snap.memory.used_pct, bar_w, theme.ascii);
    lines.push(Line::from(vec![
        Span::styled("Mem  ", theme.muted_style()),
        Span::styled(mem_bar, Style::default().fg(mem_color)),
        Span::styled(
            format!(
                " {:4.0}% ({}/{} · {} avail)",
                snap.memory.used_pct,
                format_bytes(snap.memory.used_bytes),
                format_bytes(snap.memory.total_bytes),
                format_bytes(snap.memory.available_bytes),
            ),
            theme.text_style(),
        ),
    ]));

    // Swap
    if snap.memory.swap_total_bytes > 0 {
        let sw_color = theme.threshold_color(
            snap.memory.swap_pct,
            cfg.thresholds.mem_warn,
            cfg.thresholds.mem_crit,
        );
        let sw_bar = render_bar(snap.memory.swap_pct, bar_w, theme.ascii);
        lines.push(Line::from(vec![
            Span::styled("Swap ", theme.muted_style()),
            Span::styled(sw_bar, Style::default().fg(sw_color)),
            Span::styled(
                format!(
                    " {:4.0}% ({}/{})",
                    snap.memory.swap_pct,
                    format_bytes(snap.memory.swap_used_bytes),
                    format_bytes(snap.memory.swap_total_bytes),
                ),
                theme.muted_style(),
            ),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled("Swap ", theme.muted_style()),
            Span::styled("none configured", theme.muted_style()),
        ]));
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
            lines.push(Line::from(Span::styled(
                format!(
                    "Top Processes ({} total)  CPU / Mem",
                    snap.processes.total_count
                ),
                theme.muted_style(),
            )));
            let rows = (rem_lines - 1).min(snap.processes.top_cpu.len());
            let name_w = if inner.width >= 60 {
                18
            } else if inner.width >= 54 {
                14
            } else {
                10
            };
            for i in 0..rows {
                let c = &snap.processes.top_cpu[i];
                let m = snap.processes.top_mem.get(i);
                let left = format!(
                    "{:<w$} {:>4.1}%",
                    truncate_str(&c.name, name_w),
                    c.cpu_pct,
                    w = name_w
                );
                let right = if let Some(me) = m {
                    format!(
                        " │ {:<w$} {:>5}",
                        truncate_str(&me.name, name_w),
                        format_bytes(me.rss_bytes),
                        w = name_w
                    )
                } else {
                    String::new()
                };
                lines.push(Line::from(vec![
                    Span::styled(left, theme.text_style()),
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

fn push_network_lines<'a>(
    lines: &mut Vec<Line<'a>>,
    snap: &'a Snapshot,
    theme: &Theme,
    wide: bool,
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

    lines.push(Line::from(vec![
        Span::styled(format!("{} ", iface), theme.title_style()),
        Span::styled(&snap.network.link_state, Style::default().fg(state_color)),
        Span::styled(format!(" · {}{}", ip, meta_str), theme.text_style()),
    ]));

    lines.push(Line::from(vec![
        Span::styled("RX ", Style::default().fg(theme.ok)),
        Span::styled(
            format!("{:<9}", format_rate(snap.network.rx_bps)),
            theme.text_style(),
        ),
        Span::styled(" TX ", Style::default().fg(theme.accent)),
        Span::styled(
            format!("{:<9}", format_rate(snap.network.tx_bps)),
            theme.text_style(),
        ),
        Span::styled(
            format!(
                " (tot {}/{})",
                format_bytes(snap.network.rx_total_bytes),
                format_bytes(snap.network.tx_total_bytes)
            ),
            theme.muted_style(),
        ),
    ]));

    if wide && !snap.network.secondary_ips.is_empty() {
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
    push_network_lines(&mut lines, snap, theme, true);

    let rem = inner.height.saturating_sub(lines.len() as u16);
    let show_both = rem >= 4;
    let show_rx = rem >= 1;
    let spark_total_h = if show_both {
        rem.min(6)
    } else if show_rx {
        rem.min(2)
    } else {
        0
    };
    let text_h = inner.height.saturating_sub(spark_total_h);
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(inner.x, inner.y, inner.width, text_h),
    );

    if show_both {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(Rect::new(
                inner.x,
                inner.y + text_h,
                inner.width,
                spark_total_h,
            ));
        snap.network.rx_history.copy_to(&mut scratch.rx_hist);
        snap.network.tx_history.copy_to(&mut scratch.tx_hist);
        let max_pts = inner.width as usize;
        let rx_skip = scratch.rx_hist.len().saturating_sub(max_pts);
        let tx_skip = scratch.tx_hist.len().saturating_sub(max_pts);
        frame.render_widget(
            Sparkline::default()
                .data(&scratch.rx_hist[rx_skip..])
                .style(Style::default().fg(theme.ok)),
            rows[0],
        );
        frame.render_widget(
            Sparkline::default()
                .data(&scratch.tx_hist[tx_skip..])
                .style(Style::default().fg(theme.accent)),
            rows[1],
        );
    } else if show_rx {
        snap.network.rx_history.copy_to(&mut scratch.rx_hist);
        let rx_skip = scratch.rx_hist.len().saturating_sub(inner.width as usize);
        frame.render_widget(
            Sparkline::default()
                .data(&scratch.rx_hist[rx_skip..])
                .style(Style::default().fg(theme.ok)),
            Rect::new(inner.x, inner.y + text_h, inner.width, spark_total_h),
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
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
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

    let mut lines = Vec::new();
    if cfg.panels.network {
        push_network_lines(&mut lines, snap, theme, inner.width >= 56);
    }
    if cfg.panels.access {
        let max_ssh = if inner.height >= 10 { 4 } else { 2 };
        push_access_lines(&mut lines, snap, theme, max_ssh);
    }

    let spark_h = if cfg.panels.network && inner.height >= lines.len() as u16 + 2 {
        (inner.height - lines.len() as u16).min(2)
    } else {
        0
    };
    let text_h = inner.height.saturating_sub(spark_h);
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(inner.x, inner.y, inner.width, text_h),
    );

    if spark_h > 0 {
        snap.network.rx_history.copy_to(&mut scratch.rx_hist);
        let rx_skip = scratch.rx_hist.len().saturating_sub(inner.width as usize);
        let spark_area = Rect::new(inner.x, inner.y + text_h, inner.width, spark_h);
        let spark = Sparkline::default()
            .data(&scratch.rx_hist[rx_skip..])
            .style(Style::default().fg(theme.ok));
        frame.render_widget(spark, spark_area);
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
        let bar = render_bar(m.used_pct, bar_w, theme.ascii);
        lines.push(Line::from(vec![
            Span::styled(
                format!(
                    "{:<mw$} ",
                    truncate_str(&m.mount_point, mount_w),
                    mw = mount_w
                ),
                theme.text_style(),
            ),
            Span::styled(bar, Style::default().fg(c)),
            Span::styled(
                format!(
                    " {:>4.0}% {}/{} ({} free)",
                    m.used_pct,
                    format_bytes(m.used_bytes),
                    format_bytes(m.total_bytes),
                    format_bytes(m.free_bytes)
                ),
                theme.text_style(),
            ),
        ]));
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

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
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
                    spans.push(Span::styled(
                        format!("{} ", render_bar(pct_used as f32, bar_w, theme.ascii)),
                        Style::default().fg(c),
                    ));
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
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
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
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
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

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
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
