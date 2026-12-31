# PulseHUD

[![CI](https://github.com/bl4ckb1rd/pulsehud/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/bl4ckb1rd/pulsehud/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/bl4ckb1rd/pulsehud)](https://github.com/bl4ckb1rd/pulsehud/releases/latest)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/Rust-1.88%2B-orange)
![Wayland](https://img.shields.io/badge/Wayland-wlr--layer--shell-38bdf8)

**PulseHUD** is a lightweight, pure-Rust Wayland desktop system monitor HUD inspired by Conky — built with `smithay-client-toolkit`, `tiny-skia`, and `cosmic-text`, featuring native **KDE Plasma 6 frosted glass blur**, multi-monitor support, and a live cross-desktop system tray menu.

![PulseHUD on KDE Plasma 6 Wayland](docs/screenshots/hub.png)

### Gallery

| Full Desktop | HUD Close-Up | HUD + Plasma Tray Icon | Runtime Tray Menu |
| :---: | :---: | :---: | :---: |
| ![Full Desktop](docs/screenshots/desktop.jpg) | ![HUD Close-Up](docs/screenshots/hud-closeup.jpg) | ![HUD and Panel](docs/screenshots/hud-panel.jpg) | ![Tray Menu](docs/screenshots/tray-menu.jpg) |

## Highlights

- **Wayland Native & Multi-Monitor:** Anchored via `wlr-layer-shell` (`Layer::Bottom`), renders across all connected displays (`outputs = "all"`, `"focused"`, or specific output names), handles monitor hotplug/unplug, supports full click-through, and adapts cleanly to HiDPI scales.
- **Native KDE Frosted Blur:** Binds `org_kde_kwin_blur_manager` per card on KDE Plasma 6 (automatically skipped on non-KDE compositors).
- **Runtime System Tray (`StatusNotifierItem`):** Toggle modules, corner position, active displays, blur, click-through, theme presets (`Obsidian Glass`, `Nord Frost`, `Catppuccin Mocha`, `Minimal Clear`), card opacity, and refresh rate live — auto-saved to `~/.config/pulsehud/config.toml`. Works on KDE Plasma, Waybar (Hyprland/Sway/Niri), COSMIC, XFCE, and GNOME (AppIndicator), and degrades gracefully if no tray host exists.
- **Zero-Overhead Telemetry:** Direct `/proc`, `/sys/class/hwmon`, `/sys/class/drm`, and `/sys/class/power_supply` readers — zero external shell commands, no GPU idle loop, ~10–20 MB RAM.
- **Live Config Hot-Reload:** Edits to `~/.config/pulsehud/config.toml` apply immediately without restarting.

## Modules

- **Header:** Local clock, date, hostname, kernel version, uptime, and load average.
- **CPU:** Total utilization, average frequency (GHz), package temperature, 60s sparkline, and per-core bar grid.
- **GPU:** Utilization, VRAM used/total (or shared memory), clock (`sclk`), power draw (W), temperature, and 60s sparkline. Supports **AMD** (`amdgpu` sysfs), **NVIDIA** (runtime `dlopen` of `libnvidia-ml.so.1` + `nouveau` sysfs fallback), **Intel** (`i915`/`xe` sysfs), and generic DRM GPUs, with optional multi-GPU selection (`gpu_select` / System Tray).
- **Memory & Storage:** RAM, Swap, and disk mounts (with Btrfs/ZFS subvolume pool deduplication).
- **Thermals, Fans & Power:** Auto-discovered `hwmon` temperatures (CPU, GPU, NVMe, Wi-Fi), hardware fan RPMs, battery status, and USB-C PD wattage.
- **Network:** Active default-route interface (Wi-Fi/Ethernet), IPv4 address, live RX/TX throughput, and dual sparkline.
- **Top Processes:** Live top CPU/RAM consumers.

## Compositor Compatibility

| Compositor / Desktop | Layer-Shell HUD | Frosted Blur | System Tray |
| --- | --- | --- | --- |
| **KDE Plasma 6 (Wayland)** | Native | Native (`kwin_blur`) | Native |
| **Hyprland** | Native | Via `layerrule = blur, pulsehud` | Waybar / AGS / Quickshell |
| **Sway / Niri / River** | Native | Translucent glass | Waybar / tray host |
| **COSMIC** | Native | Translucent glass | Native |

## Installation

### Prebuilt Packages (GitHub Releases)

Download the latest `.deb`, `.rpm`, or `.tar.gz` from the [Releases](https://github.com/bl4ckb1rd/pulsehud/releases/latest) page:

```bash
# Debian / Ubuntu / Pop!_OS / Mint
sudo apt install ./pulsehud_*.deb

# Fedora / RHEL / openSUSE
sudo dnf install ./pulsehud-*.rpm
```

Enable autostart:
```bash
systemctl --user enable --now pulsehud.service
```

### Arch Linux / Manjaro

A source `PKGBUILD` ([packaging/arch/PKGBUILD](packaging/arch/PKGBUILD)) and a prebuilt binary `PKGBUILD-bin` ([packaging/arch/PKGBUILD-bin](packaging/arch/PKGBUILD-bin)) are included:
```bash
# Build from source
cd packaging/arch && makepkg -si

# Or install the prebuilt binary (fast, no Rust toolchain required)
cd packaging/arch && makepkg -p PKGBUILD-bin -si

systemctl --user enable --now pulsehud.service
```

### Cargo (`crates.io`)

```bash
cargo install pulsehud --locked
```

### Nix / NixOS (Flakes)

```bash
nix run github:bl4ckb1rd/pulsehud
```

### Build from Source & Local Autostart

Prerequisites: Rust toolchain (`>= 1.88`) and Wayland/fontconfig dev libraries (`wayland`, `libxkbcommon`, `fontconfig`).

```bash
cargo build --release
./target/release/pulsehud
```

To install locally with the hardened `systemd --user` service (`NoNewPrivileges`, `PrivateTmp`, `ProtectSystem=strict`, `MemoryMax=256M`, `CPUQuota=15%`):

```bash
mkdir -p ~/.local/bin ~/.config/pulsehud ~/.config/systemd/user
cp target/release/pulsehud ~/.local/bin/
cp config.example.toml ~/.config/pulsehud/config.toml
cp pulsehud.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now pulsehud.service
```

## CLI Options

```bash
# Inspect all detected hardware sensors, fans, GPU, disks, and network
pulsehud --dump-sensors

# Render a headless preview PNG (useful for tweaking themes)
pulsehud --render-png /tmp/pulsehud-preview.png

# Use a custom config file
pulsehud --config ./config.example.toml

# Run without the system tray icon
pulsehud --no-tray
```

## Configuration

Copy [config.example.toml](config.example.toml) to `~/.config/pulsehud/config.toml` (or use the system tray menu, which creates and updates it automatically):

```toml
[window]
width = 344
anchor = "top-right"   # top-right | top-left | bottom-right | bottom-left
layer = "bottom"       # bottom | background | top | overlay
outputs = "all"        # all | focused | "DP-1,eDP-1"
click_through = true
blur = true
tray = true
refresh_ms = 1000
```

## Security & Contributing

- See [SECURITY.md](SECURITY.md) for the security model and vulnerability reporting.
- See [CONTRIBUTING.md](CONTRIBUTING.md) for development, fuzzing, and PR guidelines.

## License

Licensed under the [GNU General Public License v3.0 or later](LICENSE).
