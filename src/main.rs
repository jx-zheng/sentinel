mod collectors;
mod config;
mod model;
mod ui;

use crate::collectors::{collect_once, CollectorHub, UpdateMsg};
use crate::config::{load_config, ColorMode};
use crate::model::Snapshot;
use crate::ui::render::{draw_dashboard, RenderScratch};
use crate::ui::theme::Theme;
use chrono::Local;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::env;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::process;
use std::time::{Duration, Instant};

struct CliArgs {
    config_path: Option<PathBuf>,
    ascii: bool,
    color: Option<ColorMode>,
    once: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = env::args().skip(1);
    let mut out = CliArgs {
        config_path: None,
        ascii: false,
        color: None,
        once: false,
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "sentinel {} - lightweight Linux system & AI quota dashboard\n\
                     USAGE:\n  sentinel [OPTIONS]\n\n\
                     OPTIONS:\n  \
                     --config <PATH>   Path to TOML config file\n  \
                     --ascii           Use ASCII borders and bars\n  \
                     --color <MODE>    Color mode: auto | truecolor | 256 | basic\n  \
                     --once            Collect one snapshot, print summary, and exit\n  \
                     -V, --version     Print version\n  \
                     -h, --help        Print help",
                    env!("CARGO_PKG_VERSION")
                );
                process::exit(0);
            }
            "-V" | "--version" => {
                println!("sentinel {}", env!("CARGO_PKG_VERSION"));
                process::exit(0);
            }
            "--config" => {
                let p = args.next().ok_or("--config requires a path")?;
                out.config_path = Some(PathBuf::from(p));
            }
            "--ascii" => out.ascii = true,
            "--once" => out.once = true,
            "--color" => {
                let val = args.next().ok_or("--color requires a value")?;
                out.color = Some(match val.as_str() {
                    "auto" => ColorMode::Auto,
                    "truecolor" => ColorMode::Truecolor,
                    "256" => ColorMode::Ansi256,
                    "basic" => ColorMode::Basic,
                    _ => return Err(format!("invalid --color value: {}", val)),
                });
            }
            other => return Err(format!("unknown argument: {}", other)),
        }
    }
    Ok(out)
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn new() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

fn main() {
    let cli = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("sentinel: {}", e);
            process::exit(2);
        }
    };

    let (mut cfg, _loaded_path) = match load_config(cli.config_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sentinel config error: {}", e);
            process::exit(1);
        }
    };

    if cli.ascii {
        cfg.general.ascii_mode = true;
    }
    if let Some(cm) = cli.color {
        cfg.general.color_mode = cm;
    }

    if cli.once {
        let snap = collect_once(&cfg);
        let mut extras = String::new();
        if let Some(pct) = snap.power.battery_pct {
            let st = snap.power.battery_status.as_deref().unwrap_or("unknown");
            extras.push_str(&format!(" | bat={}% ({})", pct, st));
        }
        if let Some(w) = snap.power.power_watts {
            if let Some(ref src) = snap.power.power_source {
                extras.push_str(&format!(" | pwr={:.1}W ({})", w, src));
            } else {
                extras.push_str(&format!(" | pwr={:.1}W", w));
            }
        } else {
            extras.push_str(" | pwr=unavailable");
        }
        println!(
            "{} | cpu={:.1}% | mem={:.1}% | net={:?}{} | ai_providers={}",
            snap.host.hostname,
            snap.cpu.total_pct,
            snap.memory.used_pct,
            snap.network.primary_iface,
            extras,
            snap.ai.providers.len()
        );
        return;
    }

    let theme = Theme::from_config(cfg.general.color_mode, cfg.general.ascii_mode);
    let mut guard = match TerminalGuard::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("failed to initialize terminal: {}", e);
            process::exit(1);
        }
    };

    let (hub, rx) = CollectorHub::start(cfg.clone());
    let mut snap = Snapshot::default();
    let mut scratch = RenderScratch::default();
    let mut paused = false;
    let mut show_help = false;

    let render_interval = Duration::from_millis(cfg.general.render_interval_ms.clamp(250, 5000));
    let mut last_draw = Instant::now() - render_interval;
    let mut last_clock_sec: i64 = Local::now().timestamp() - 1;
    let mut dirty = true;

    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                UpdateMsg::Fast {
                    host,
                    cpu,
                    memory,
                    network,
                    power,
                } => {
                    snap.host = host;
                    snap.cpu = *cpu;
                    snap.memory = memory;
                    snap.network = *network;
                    snap.power = power;
                }
                UpdateMsg::Medium { processes, access } => {
                    snap.processes = processes;
                    snap.access = access;
                }
                UpdateMsg::Slow {
                    storage,
                    peripherals,
                    integrations,
                } => {
                    snap.storage = storage;
                    snap.peripherals = peripherals;
                    snap.integrations = integrations;
                }
                UpdateMsg::Ai { ai } => {
                    snap.ai = ai;
                }
            }
            snap.last_render_update = Some(Local::now());
            dirty = true;
        }

        let now_local = Local::now();
        let now_sec = now_local.timestamp();
        let clock_tick = now_sec != last_clock_sec;

        if (dirty && last_draw.elapsed() >= render_interval) || clock_tick {
            if let Err(e) = guard.terminal.draw(|f| {
                draw_dashboard(f, &snap, &cfg, &theme, paused, show_help, &mut scratch);
            }) {
                eprintln!("render error: {}", e);
                break;
            }
            last_clock_sec = now_sec;
            if dirty {
                last_draw = Instant::now();
                dirty = false;
            }
        }

        // Sleep until the next wall-clock second or stats render tick instead of busy-waiting.
        let subsec_ms = Local::now().timestamp_subsec_millis() as u64;
        let ms_to_next_sec = 1000u64.saturating_sub(subsec_ms).saturating_add(5);
        let poll_timeout = if dirty {
            let stats_wait = render_interval.saturating_sub(last_draw.elapsed());
            Duration::from_millis(ms_to_next_sec).min(stats_wait)
        } else {
            Duration::from_millis(ms_to_next_sec)
        }
        .clamp(Duration::from_millis(50), Duration::from_millis(1005));
        if event::poll(poll_timeout).unwrap_or(false) {
            if let Ok(ev) = event::read() {
                match ev {
                    Event::Key(k) if k.kind == KeyEventKind::Press => {
                        let mut immediate_redraw = true;
                        match k.code {
                            KeyCode::Char('q') => break,
                            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                                break
                            }
                            KeyCode::Char('r') => {
                                hub.trigger_refresh();
                            }
                            KeyCode::Char('p') => {
                                paused = !paused;
                                hub.set_paused(paused);
                            }
                            KeyCode::Char('?') => {
                                show_help = !show_help;
                            }
                            KeyCode::Esc if show_help => {
                                show_help = false;
                            }
                            _ => immediate_redraw = false,
                        }
                        if immediate_redraw {
                            let _ = guard.terminal.draw(|f| {
                                draw_dashboard(
                                    f,
                                    &snap,
                                    &cfg,
                                    &theme,
                                    paused,
                                    show_help,
                                    &mut scratch,
                                );
                            });
                            last_draw = Instant::now();
                            last_clock_sec = Local::now().timestamp();
                            dirty = false;
                        }
                    }
                    Event::Resize(_, _) => {
                        let _ = guard.terminal.clear();
                        let _ = guard.terminal.draw(|f| {
                            draw_dashboard(f, &snap, &cfg, &theme, paused, show_help, &mut scratch);
                        });
                        last_draw = Instant::now();
                        last_clock_sec = Local::now().timestamp();
                        dirty = false;
                    }
                    _ => {}
                }
            }
        }
    }

    hub.shutdown();
}
