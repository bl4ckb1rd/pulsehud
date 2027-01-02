mod tray;
mod wayland;

use anyhow::Result;
use clap::Parser;
use pulsehud::config::{Config, ConfigWatcher};
use pulsehud::metrics::{format_bytes, format_rate, format_uptime, MetricsCollector};
use pulsehud::render;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use tray::TrayController;

#[derive(Debug, Parser)]
#[command(
    name = "pulsehud",
    about = "Lightweight pure-Rust Wayland layer-shell system monitor HUD with native KDE frosted blur"
)]
struct Cli {
    /// Path to TOML config file (defaults to ~/.config/pulsehud/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Print all detected hardware sensors, GPU, disks, and network metrics and exit
    #[arg(long)]
    dump_sensors: bool,

    /// Render a single frame to a PNG file (for headless visual inspection)
    #[arg(long)]
    render_png: Option<PathBuf>,

    /// Disable the StatusNotifierItem system tray icon
    #[arg(long)]
    no_tray: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg_path = cli.config.unwrap_or_else(Config::default_path);
    let cfg = Config::load_or_default(&cfg_path)?;

    if cli.dump_sensors {
        return dump_sensors(&cfg);
    }

    if let Some(png_path) = cli.render_png {
        return render_preview_png(&cfg, &png_path);
    }

    let (tray_tx, tray_rx) = mpsc::channel();
    let tray = if cfg.window.tray && !cli.no_tray {
        TrayController::spawn(cfg.clone(), cfg_path.clone(), tray_tx)
    } else {
        None
    };

    let watcher = ConfigWatcher::new(cfg_path);
    wayland::run(cfg, watcher, tray, tray_rx)
}

fn dump_sensors(cfg: &Config) -> Result<()> {
    let mut collector = MetricsCollector::new();
    // Short sleep so CPU & network deltas are non-zero
    thread::sleep(Duration::from_millis(350));
    let snap = collector.sample(&cfg.modules);

    println!(
        "Host: {} (kernel {}, up {}, load {:.2} {:.2} {:.2})",
        snap.host.hostname,
        snap.host.kernel,
        format_uptime(snap.host.uptime_secs),
        snap.host.load_avg.0,
        snap.host.load_avg.1,
        snap.host.load_avg.2
    );
    println!(
        "CPU:  {:.1}% ({} cores, {:?} GHz, temp {:?}°C)",
        snap.cpu.total_percent,
        snap.cpu.per_core.len(),
        snap.cpu.freq_ghz,
        snap.hwmon.cpu_temp_c
    );
    let avail_gpus = collector.available_gpus();
    if avail_gpus.len() > 1 {
        let list: Vec<String> = avail_gpus
            .iter()
            .map(|(id, name)| format!("{id} ({name})"))
            .collect();
        println!("GPUs detected: {}", list.join(", "));
    }
    for g in &snap.gpus {
        println!(
            "GPU:  {} [{}] — {:.0}% | VRAM {} / {} | {:?} MHz | {:?}°C | {:?} W | fan {:?} RPM",
            g.name,
            g.id,
            g.busy_percent,
            format_bytes(g.vram_used_bytes),
            format_bytes(g.vram_total_bytes),
            g.sclk_mhz,
            g.temp_c,
            g.power_watts,
            g.fan_rpm
        );
    }
    println!(
        "RAM:  {} / {} | Swap: {} / {}",
        format_bytes(snap.memory.ram_used_bytes),
        format_bytes(snap.memory.ram_total_bytes),
        format_bytes(snap.memory.swap_used_bytes),
        format_bytes(snap.memory.swap_total_bytes)
    );
    for d in &snap.disks {
        println!(
            "Disk: {} — {} / {}",
            d.mount,
            format_bytes(d.used_bytes),
            format_bytes(d.total_bytes)
        );
    }
    if snap.disk_io.read_bytes_per_sec > 0.0 || snap.disk_io.write_bytes_per_sec > 0.0 {
        println!(
            "Disk IO: R {} | W {}",
            format_rate(snap.disk_io.read_bytes_per_sec),
            format_rate(snap.disk_io.write_bytes_per_sec)
        );
    }
    if snap.systemd_failed_units > 0 {
        println!("systemd failed units: {}", snap.systemd_failed_units);
    }
    if let Some(m) = &snap.media {
        println!(
            "Media: {} — {} ({}, {})",
            m.title,
            m.artist,
            m.player,
            if m.playing { "playing" } else { "paused" }
        );
    }
    if let Some(n) = &snap.network {
        let link = n
            .signal_dbm
            .map(|d| format!(" {d} dBm"))
            .or_else(|| n.link_speed_mbps.map(|m| format!(" {m} Mb/s")))
            .unwrap_or_default();
        println!(
            "Net:  {} ({}{} ) IP={:?} ↓ {}  ↑ {}",
            n.interface,
            if n.is_wifi { "Wi-Fi" } else { "Eth" },
            link,
            n.ipv4,
            format_rate(n.rx_bytes_per_sec),
            format_rate(n.tx_bytes_per_sec)
        );
    }
    println!("\nTemperatures ({}):", snap.hwmon.temps.len());
    for t in &snap.hwmon.temps {
        println!("  {:24} {:16} {:.1}°C", t.chip, t.label, t.celsius);
    }
    println!("\nFans ({}):", snap.hwmon.fans.len());
    for f in &snap.hwmon.fans {
        println!("  {:24} {:16} {} RPM", f.chip, f.label, f.rpm);
    }
    if let Some(b) = &snap.hwmon.battery {
        println!(
            "\nBattery: {}% ({}) power={:?}W",
            b.percent, b.status, b.power_watts
        );
    }
    if let Some(w) = snap.hwmon.usbc_watts {
        println!("USB-C PD: {:.1}W", w);
    }
    if !snap.top_processes.is_empty() {
        println!("\nTop Processes:");
        for p in &snap.top_processes {
            println!(
                "  {:>6}  {:20} {:5.1}%  {:>6.0} MB",
                p.pid, p.name, p.cpu_percent, p.mem_mb
            );
        }
    }
    Ok(())
}

fn render_preview_png(cfg: &Config, path: &PathBuf) -> Result<()> {
    let mut collector = MetricsCollector::new();
    let mut renderer = render::HudRenderer::new();
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(120));
        let _ = collector.sample(&cfg.modules);
    }
    let snap = collector.sample(&cfg.modules);
    let frame = renderer.render(cfg, &snap, cfg.window.scale.unwrap_or(2.0));
    frame.pixmap.save_png(path)?;
    println!(
        "Saved preview PNG ({}x{} px, {} cards) to {}",
        frame.pixmap.width(),
        frame.pixmap.height(),
        frame.cards.len(),
        path.display()
    );
    Ok(())
}
