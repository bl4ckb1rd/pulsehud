# AGENTS.md — PulseHUD Engineering Guide

## Project Summary

**PulseHUD** is a lightweight, pure-Rust Wayland `wlr-layer-shell` system monitor HUD (`GPL-3.0-or-later`, MSRV `1.88`) with native optional KDE Plasma 6 frosted glass blur (`org_kde_kwin_blur_manager`), multi-monitor hotplug support, live TOML config reload, and a cross-desktop `StatusNotifierItem` (`ksni`) system tray menu.

## Repository Layout

- `src/lib.rs` — Library root (`#![deny(clippy::undocumented_unsafe_blocks)]`), exposes `config`, `metrics`, and `render` for both the binary and fuzz targets.
- `src/main.rs` — Thin CLI entry point (`--config`, `--dump-sensors`, `--render-png`, `--no-tray`).
- `src/config.rs` — TOML schema, theme presets, `Config::sanitize()` bounds clamping, atomic `0600` `Config::save()`, `notify` live file watcher, and `parse_hex_color()`.
- `src/metrics/` — Pure-Rust `/proc` and `/sys` telemetry collectors (`system.rs`, `gpu.rs`, `hwmon.rs`, `network.rs`, `history.rs`).
- `src/render/` — `tiny-skia` 2D vector primitives (`canvas.rs`), `cosmic-text` text shaping (`text.rs`), color/heat ramps (`theme.rs`), and card layout + Wayland `ARGB8888` blitting (`mod.rs`).
- `src/wayland/mod.rs` — `smithay-client-toolkit` multi-monitor `LayerSurface` lifecycle, KWin blur regions, click-through input regions, signal handling (`SIGINT`/`SIGTERM`), and poll loop.
- `src/tray.rs` — Cross-desktop `ksni` StatusNotifierItem tray icon and live configuration menu.
- `fuzz/` — `cargo-fuzz` harness (`fuzz_parsers.rs`) for config, hex color, and UTF-8 truncation parsers.
- `deny.toml` & `.github/workflows/ci.yml` — CI formatting, linting, tests, release build, `cargo-audit`, and `cargo-deny`.

## Architectural & Security Invariants

1. **Pure Rust, Zero GUI Toolkit Deps:** Do not introduce GTK, Qt, or C GUI framework dependencies.
2. **Direct Kernel Telemetry Only:** Read `/proc` and `/sys` directly; never shell out to external CLI tools (`sensors`, `ip`, `ps`, etc.) for metrics.
3. **Graceful Cross-Desktop Degradation:** Optional compositor/DE features (`org_kde_kwin_blur_manager`, `StatusNotifierItem` D-Bus tray) must degrade cleanly without failing on non-KDE Wayland compositors (Hyprland, Sway, Niri, COSMIC).
4. **Strict `unsafe` Discipline:** `#![deny(clippy::undocumented_unsafe_blocks)]` is enforced. Every `unsafe` block must be minimal, null-checked, and preceded by a `// SAFETY:` comment.
5. **Untrusted Input & UTF-8 Safety:**
   - Never byte-slice arbitrary strings (process names, `hwmon` labels, TOML values); use `truncate_chars()` or `.is_ascii()` guards.
   - Clamp all user-supplied numeric config values in `Config::sanitize()` (including `.is_finite()` checks on floats) to prevent OOM or rendering panics.
   - Keep `Config::save()` atomic with `create_new(true)` (`O_CREAT | O_EXCL`) and `0600` permissions.
   - Canonicalize file paths before passing them to `xdg-open`.
6. **Binary Lockfile:** Keep `Cargo.lock` committed for reproducible builds and CI `cargo-audit` / `cargo-deny` scans.

## Required Verification Before Completing Changes

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

### Additional Local Checks
```bash
# Inspect live hardware sensors
./target/release/pulsehud --dump-sensors

# Headless visual render check (no Wayland session needed)
./target/release/pulsehud --render-png /tmp/pulsehud-preview.png

# Security & supply-chain audits
cargo audit
cargo deny check

# Fuzzing (requires nightly + cargo-fuzz)
cargo +nightly fuzz run fuzz_parsers -- -max_total_time=60
```
