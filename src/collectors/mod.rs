pub mod ai;
pub mod cmd;
pub mod services;
pub mod system;

use crate::config::Config;
use crate::model::{
    AccessSnapshot, AiProviderQuota, AiUsageSnapshot, CpuSnapshot, HostInfo, IntegrationsSnapshot,
    MemorySnapshot, NetworkSnapshot, PeripheralsSnapshot, PowerSnapshot, ProcessSnapshot,
    ServiceStatus, Snapshot, StorageSnapshot,
};
use chrono::Local;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Common trait for core system collectors.
pub trait SystemCollector: Send {
    #[allow(dead_code)]
    fn name(&self) -> &'static str;
    fn collect(&mut self, snap: &mut Snapshot);
}

/// Common trait for bolted-on service/tool integrations.
pub trait ServiceIntegration: Send {
    #[allow(dead_code)]
    fn name(&self) -> &'static str;
    fn collect(&mut self, cfg: &Config) -> ServiceStatus;
}

/// Common trait for AI usage/quota providers.
pub trait AiQuotaProvider: Send {
    #[allow(dead_code)]
    fn name(&self) -> &'static str;
    fn interval_secs(&self, cfg: &Config) -> u64;
    fn collect(&mut self, cfg: &Config) -> AiProviderQuota;
}

/// Messages sent from background collector tiers to the UI loop.
pub enum UpdateMsg {
    Fast {
        host: HostInfo,
        cpu: Box<CpuSnapshot>,
        memory: MemorySnapshot,
        network: Box<NetworkSnapshot>,
        power: PowerSnapshot,
    },
    Medium {
        processes: ProcessSnapshot,
        access: AccessSnapshot,
    },
    Slow {
        storage: StorageSnapshot,
        peripherals: PeripheralsSnapshot,
        integrations: IntegrationsSnapshot,
    },
    Ai {
        ai: AiUsageSnapshot,
    },
}

/// Control handle for the background collector threads.
pub struct CollectorHub {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake_lock: Arc<(Mutex<u64>, Condvar)>,
    handles: Vec<JoinHandle<()>>,
}

impl CollectorHub {
    pub fn start(cfg: Config) -> (Self, Receiver<UpdateMsg>) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let wake_lock = Arc::new((Mutex::new(0u64), Condvar::new()));

        let mut handles = Vec::new();

        handles.push(spawn_fast_worker(
            cfg.clone(),
            tx.clone(),
            stop.clone(),
            paused.clone(),
            wake_lock.clone(),
        ));
        handles.push(spawn_medium_worker(
            cfg.clone(),
            tx.clone(),
            stop.clone(),
            paused.clone(),
            wake_lock.clone(),
        ));
        handles.push(spawn_slow_worker(
            cfg.clone(),
            tx.clone(),
            stop.clone(),
            paused.clone(),
            wake_lock.clone(),
        ));
        if cfg.panels.ai_quotas {
            handles.push(spawn_ai_worker(
                cfg,
                tx,
                stop.clone(),
                paused.clone(),
                wake_lock.clone(),
            ));
        }

        (
            Self {
                stop,
                paused,
                wake_lock,
                handles,
            },
            rx,
        )
    }

    pub fn set_paused(&self, is_paused: bool) {
        self.paused.store(is_paused, Ordering::Relaxed);
        if !is_paused {
            self.trigger_refresh();
        }
    }

    pub fn trigger_refresh(&self) {
        let (lock, cvar) = &*self.wake_lock;
        if let Ok(mut seq) = lock.lock() {
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
    }

    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.wake_lock;
        if let Ok(mut seq) = lock.lock() {
            *seq = seq.wrapping_add(1);
            cvar.notify_all();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

/// Collect a single full snapshot synchronously (used by `--once` mode).
pub fn collect_once(cfg: &Config) -> Snapshot {
    let mut snap = Snapshot::default();
    let mut host = system::host::HostCollector::new();
    let mut cpu = system::cpu::CpuCollector::new();
    let mut mem = system::memory::MemoryCollector::new();
    let mut net = system::network::NetworkCollector::new();
    let mut power = system::power::PowerCollector::new();
    let mut proc_col = system::processes::ProcessCollector::new(cfg.general.max_processes);
    let mut access = system::access::AccessCollector::new();
    let mut storage = system::storage::StorageCollector::new(cfg.storage.clone());
    let mut periph = system::peripherals::PeripheralsCollector::new();

    host.collect(&mut snap);
    cpu.collect(&mut snap);
    mem.collect(&mut snap);
    net.collect(&mut snap);
    power.collect(&mut snap);
    proc_col.collect(&mut snap);
    access.collect(&mut snap);
    storage.collect(&mut snap);
    periph.collect(&mut snap);

    let mut integrations = services::default_integrations(cfg);
    for svc in &mut integrations {
        snap.integrations.services.push(svc.collect(cfg));
    }
    let (failed_units, reboot_required) = services::systemd::collect_systemd_summary(cfg);
    snap.integrations.failed_units = failed_units;
    snap.integrations.reboot_required = reboot_required;

    if cfg.panels.ai_quotas {
        let mut providers = ai::default_providers(cfg);
        for p in &mut providers {
            snap.ai.providers.push(p.collect(cfg));
        }
    }
    snap.last_render_update = Some(Local::now());
    snap
}

fn wait_interval_or_wake(
    stop: &AtomicBool,
    wake_lock: &(Mutex<u64>, Condvar),
    last_seq: &mut u64,
    interval: Duration,
) -> bool {
    let (lock, cvar) = wake_lock;
    let Ok(mut guard) = lock.lock() else {
        return false;
    };
    let deadline = Instant::now() + interval;
    while !stop.load(Ordering::Relaxed) {
        if *guard != *last_seq {
            *last_seq = *guard;
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let wait_for = deadline - now;
        let (new_guard, res) = match cvar.wait_timeout(guard, wait_for) {
            Ok(v) => v,
            Err(e) => e.into_inner(),
        };
        guard = new_guard;
        if *guard != *last_seq {
            *last_seq = *guard;
            return true;
        }
        if res.timed_out() {
            return false;
        }
    }
    false
}

fn spawn_fast_worker(
    cfg: Config,
    tx: Sender<UpdateMsg>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake_lock: Arc<(Mutex<u64>, Condvar)>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("sentinel-fast".to_string())
        .spawn(move || {
            let mut host = system::host::HostCollector::new();
            let mut cpu = system::cpu::CpuCollector::new();
            let mut mem = system::memory::MemoryCollector::new();
            let mut net = system::network::NetworkCollector::new();
            let mut power = system::power::PowerCollector::new();
            let mut snap = Snapshot::default();
            let mut last_seq = 0u64;
            let interval = Duration::from_secs(cfg.intervals.fast_secs.max(1));

            while !stop.load(Ordering::Relaxed) {
                if !paused.load(Ordering::Relaxed) {
                    host.collect(&mut snap);
                    cpu.collect(&mut snap);
                    mem.collect(&mut snap);
                    net.collect(&mut snap);
                    power.collect(&mut snap);
                    let _ = tx.send(UpdateMsg::Fast {
                        host: snap.host.clone(),
                        cpu: Box::new(snap.cpu.clone()),
                        memory: snap.memory.clone(),
                        network: Box::new(snap.network.clone()),
                        power: snap.power.clone(),
                    });
                }
                wait_interval_or_wake(&stop, &wake_lock, &mut last_seq, interval);
            }
        })
        .expect("spawn fast worker")
}

fn spawn_medium_worker(
    cfg: Config,
    tx: Sender<UpdateMsg>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake_lock: Arc<(Mutex<u64>, Condvar)>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("sentinel-medium".to_string())
        .spawn(move || {
            let mut proc_col = system::processes::ProcessCollector::new(cfg.general.max_processes);
            let mut access = system::access::AccessCollector::new();
            let mut snap = Snapshot::default();
            let mut last_seq = 0u64;
            let interval = Duration::from_secs(cfg.intervals.medium_secs.max(1));

            while !stop.load(Ordering::Relaxed) {
                if !paused.load(Ordering::Relaxed) {
                    proc_col.collect(&mut snap);
                    access.collect(&mut snap);
                    let _ = tx.send(UpdateMsg::Medium {
                        processes: snap.processes.clone(),
                        access: snap.access.clone(),
                    });
                }
                wait_interval_or_wake(&stop, &wake_lock, &mut last_seq, interval);
            }
        })
        .expect("spawn medium worker")
}

fn spawn_slow_worker(
    cfg: Config,
    tx: Sender<UpdateMsg>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake_lock: Arc<(Mutex<u64>, Condvar)>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("sentinel-slow".to_string())
        .spawn(move || {
            let mut storage = system::storage::StorageCollector::new(cfg.storage.clone());
            let mut periph = system::peripherals::PeripheralsCollector::new();
            let mut integrations = services::default_integrations(&cfg);
            let mut snap = Snapshot::default();
            let mut last_seq = 0u64;
            let interval = Duration::from_secs(cfg.intervals.slow_secs.max(2));
            let mut slow_tick: u64 = 0;
            let mut cached_systemd: (Vec<String>, bool) = (Vec::new(), false);

            while !stop.load(Ordering::Relaxed) {
                let mut forced = false;
                if !paused.load(Ordering::Relaxed) {
                    storage.collect(&mut snap);
                    periph.collect(&mut snap);
                    let mut svc_statuses = Vec::with_capacity(integrations.len());
                    for svc in &mut integrations {
                        svc_statuses.push(svc.collect(&cfg));
                    }
                    if slow_tick.is_multiple_of(4) {
                        cached_systemd = services::systemd::collect_systemd_summary(&cfg);
                    }
                    slow_tick = slow_tick.wrapping_add(1);
                    let _ = tx.send(UpdateMsg::Slow {
                        storage: snap.storage.clone(),
                        peripherals: snap.peripherals.clone(),
                        integrations: IntegrationsSnapshot {
                            services: svc_statuses,
                            failed_units: cached_systemd.0.clone(),
                            reboot_required: cached_systemd.1,
                        },
                    });
                }
                if wait_interval_or_wake(&stop, &wake_lock, &mut last_seq, interval) {
                    forced = true;
                }
                if forced {
                    slow_tick = 0;
                }
            }
        })
        .expect("spawn slow worker")
}

fn spawn_ai_worker(
    cfg: Config,
    tx: Sender<UpdateMsg>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    wake_lock: Arc<(Mutex<u64>, Condvar)>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("sentinel-ai".to_string())
        .spawn(move || {
            let mut providers = ai::default_providers(&cfg);
            let mut last_runs: Vec<Option<Instant>> = vec![None; providers.len()];
            let mut cached: Vec<Option<AiProviderQuota>> = vec![None; providers.len()];
            let mut last_seq = 0u64;

            while !stop.load(Ordering::Relaxed) {
                let mut forced = false;
                if !paused.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let mut updated = false;
                    for (idx, p) in providers.iter_mut().enumerate() {
                        let iv = Duration::from_secs(p.interval_secs(&cfg).max(15));
                        let due = match last_runs[idx] {
                            None => true,
                            Some(t) => now.duration_since(t) >= iv,
                        };
                        if due {
                            cached[idx] = Some(p.collect(&cfg));
                            last_runs[idx] = Some(Instant::now());
                            updated = true;
                        }
                    }
                    if updated {
                        let list = cached.iter().filter_map(|c| c.clone()).collect();
                        let _ = tx.send(UpdateMsg::Ai {
                            ai: AiUsageSnapshot { providers: list },
                        });
                    }
                }
                if wait_interval_or_wake(&stop, &wake_lock, &mut last_seq, Duration::from_secs(5)) {
                    forced = true;
                }
                if forced {
                    // On explicit user refresh (`r`), clear last_runs so due check runs immediately
                    last_runs.fill(None);
                }
            }
        })
        .expect("spawn ai worker")
}
