mod dbus_extras;
pub mod gpu;
mod gpu_nvml;
pub mod history;
pub mod hwmon;
pub mod network;
pub mod system;

use crate::config::ModulesConfig;
pub use dbus_extras::{mpris_play_pause, MediaSnapshot};
use dbus_extras::{MprisCollector, SystemdHealthCollector};
use gpu::{GpuCollector, GpuSnapshot};
use history::RingBuffer;
use hwmon::{read_hwmon, HwmonSnapshot};
use network::{NetworkCollector, NetworkSnapshot};
use std::collections::HashMap;
use system::{
    CpuSnapshot, DiskIoSnapshot, DiskSnapshot, HostInfo, MemorySnapshot, ProcessEntry,
    SystemCollector,
};

#[derive(Debug, Clone)]
pub struct MetricsSnapshot {
    pub host: HostInfo,
    pub cpu: CpuSnapshot,
    pub gpus: Vec<GpuSnapshot>,
    pub memory: MemorySnapshot,
    pub disks: Vec<DiskSnapshot>,
    pub disk_io: DiskIoSnapshot,
    pub hwmon: HwmonSnapshot,
    pub network: Option<NetworkSnapshot>,
    pub media: Option<MediaSnapshot>,
    pub systemd_failed_units: usize,
    pub top_processes: Vec<ProcessEntry>,
    pub cpu_history: Vec<f32>,
    pub gpu_histories: Vec<Vec<f32>>,
    pub net_rx_history: Vec<f32>,
    pub net_tx_history: Vec<f32>,
}

pub struct MetricsCollector {
    sys: SystemCollector,
    gpu: GpuCollector,
    net: NetworkCollector,
    mpris: MprisCollector,
    systemd_health: SystemdHealthCollector,
    cpu_hist: RingBuffer,
    gpu_hists: HashMap<String, RingBuffer>,
    net_rx_hist: RingBuffer,
    net_tx_hist: RingBuffer,
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsCollector {
    pub fn new() -> Self {
        Self {
            sys: SystemCollector::new(),
            gpu: GpuCollector::new(),
            net: NetworkCollector::new(),
            mpris: MprisCollector::new(),
            systemd_health: SystemdHealthCollector::new(),
            cpu_hist: RingBuffer::new(60),
            gpu_hists: HashMap::new(),
            net_rx_hist: RingBuffer::new(60),
            net_tx_hist: RingBuffer::new(60),
        }
    }

    pub fn available_gpus(&self) -> Vec<(String, String)> {
        self.gpu.available_gpus()
    }

    pub fn sample(&mut self, modules: &ModulesConfig) -> MetricsSnapshot {
        let host = self.sys.sample_host();
        let (cpu, cpu_delta) = self.sys.sample_cpu();
        let gpus = self.gpu.sample(&modules.gpu_select);
        let memory = self.sys.sample_memory();
        let disks = self.sys.sample_disks(&modules.disk_mounts);
        let disk_io = self.sys.sample_disk_io();
        let hwmon = read_hwmon();
        let network = self.net.sample(modules.net_interface.as_deref());
        let media = if modules.media {
            self.mpris.sample()
        } else {
            None
        };
        let systemd_failed_units = if modules.systemd_failed {
            self.systemd_health.sample()
        } else {
            0
        };
        let top_processes = if modules.top_processes {
            self.sys.sample_top_processes(
                cpu_delta,
                cpu.per_core.len(),
                modules.top_processes_count,
            )
        } else {
            Vec::new()
        };

        self.cpu_hist.push(cpu.total_percent);
        let mut gpu_histories = Vec::with_capacity(gpus.len());
        for g in &gpus {
            let hist = self
                .gpu_hists
                .entry(g.id.clone())
                .or_insert_with(|| RingBuffer::new(60));
            hist.push(g.busy_percent);
            gpu_histories.push(hist.as_vec());
        }
        self.net_rx_hist.push(
            network
                .as_ref()
                .map(|n| n.rx_bytes_per_sec as f32)
                .unwrap_or(0.0),
        );
        self.net_tx_hist.push(
            network
                .as_ref()
                .map(|n| n.tx_bytes_per_sec as f32)
                .unwrap_or(0.0),
        );

        MetricsSnapshot {
            host,
            cpu,
            gpus,
            memory,
            disks,
            disk_io,
            hwmon,
            network,
            media,
            systemd_failed_units,
            top_processes,
            cpu_history: self.cpu_hist.as_vec(),
            gpu_histories,
            net_rx_history: self.net_rx_hist.as_vec(),
            net_tx_history: self.net_tx_hist.as_vec(),
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.0} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_rate(bytes_per_sec: f64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    if bytes_per_sec >= MB {
        format!("{:.1} MB/s", bytes_per_sec / MB)
    } else if bytes_per_sec >= KB {
        format!("{:.0} KB/s", bytes_per_sec / KB)
    } else {
        format!("{:.0} B/s", bytes_per_sec)
    }
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}d {hours:02}h {mins:02}m")
    } else {
        format!("{hours}h {mins:02}m")
    }
}
