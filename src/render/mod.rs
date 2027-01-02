pub mod canvas;
pub mod text;
pub mod theme;

use crate::config::Config;
use crate::metrics::gpu::shorten_gpu_name;
use crate::metrics::hwmon::curated_temps;
use crate::metrics::{format_bytes, format_rate, format_uptime, MetricsSnapshot};
use canvas::{
    draw_card, draw_core_grid, draw_dot, draw_progress_bar, draw_sparkline, fill_rounded_rect,
    BarStyle,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use text::TextRenderer;
use theme::Theme;
use tiny_skia::Pixmap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardRect {
    pub kind: &'static str,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct RenderedFrame {
    pub pixmap: Pixmap,
    pub logical_width: u32,
    pub logical_height: u32,
    pub cards: Vec<CardRect>,
}

pub struct HudRenderer {
    text: TextRenderer,
    card_cache: HashMap<CardKind, (u64, Pixmap)>,
}

impl Default for HudRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl HudRenderer {
    pub fn new() -> Self {
        Self {
            text: TextRenderer::new(),
            card_cache: HashMap::new(),
        }
    }

    pub fn render(&mut self, cfg: &Config, snap: &MetricsSnapshot, scale: f32) -> RenderedFrame {
        self.text.set_font_scale(cfg.theme.font_scale);
        let theme = Theme::from_config(&cfg.theme);
        if cfg.window.layout.eq_ignore_ascii_case("horizontal") {
            return self.render_horizontal(cfg, snap, &theme, scale);
        }
        let w = cfg.window.width as f32;
        let pad = 14.0_f32;
        let gap = theme.card_gap;

        // Pass 1: compute card heights
        let mut cards_layout: Vec<(CardKind, f32)> = Vec::new();
        let m = &cfg.modules;

        if m.header {
            cards_layout.push((CardKind::Header, 76.0));
        }
        if m.cpu {
            cards_layout.push((CardKind::Cpu, 134.0));
        }
        if m.gpu {
            for idx in 0..snap.gpus.len() {
                cards_layout.push((CardKind::Gpu(idx), 114.0));
            }
        }
        if m.memory || (m.disks && !snap.disks.is_empty()) {
            let mut h = 36.0;
            if m.memory {
                h += 38.0;
                if snap.memory.swap_total_bytes > 0 {
                    h += 28.0;
                }
            }
            if m.disks {
                h += (snap.disks.len() as f32) * 30.0;
            }
            cards_layout.push((CardKind::MemoryDisks, h + 8.0));
        }
        if m.thermals_fans {
            let temps = curated_temps(&snap.hwmon.temps);
            let temp_rows = temps.len().div_ceil(2);
            let fan_rows = snap.hwmon.fans.len().div_ceil(2);
            let has_power = snap.hwmon.battery.is_some() || snap.hwmon.usbc_watts.is_some();
            let mut h = 36.0 + (temp_rows as f32) * 28.0;
            if fan_rows > 0 {
                h += 6.0 + (fan_rows as f32) * 26.0;
            }
            if has_power {
                h += 26.0;
            }
            cards_layout.push((CardKind::ThermalsFans, h + 8.0));
        }
        if m.network && snap.network.is_some() {
            cards_layout.push((CardKind::Network, 106.0));
        }
        if m.media && snap.media.is_some() {
            cards_layout.push((CardKind::Media, 68.0));
        }
        if m.top_processes && !snap.top_processes.is_empty() {
            let h = 38.0 + (snap.top_processes.len() as f32) * 21.0 + 6.0;
            cards_layout.push((CardKind::TopProcesses, h));
        }

        if !m.order.is_empty() {
            let mut ordered = Vec::with_capacity(cards_layout.len());
            for key in &m.order {
                let k = key.trim().to_ascii_lowercase();
                for (i, &(kind, _)) in cards_layout.iter().enumerate() {
                    if card_kind_key(kind) == k {
                        ordered.push(i);
                    }
                }
            }
            let mut seen = vec![false; cards_layout.len()];
            let mut next_layout = Vec::with_capacity(cards_layout.len());
            for idx in ordered {
                if !seen[idx] {
                    seen[idx] = true;
                    next_layout.push(cards_layout[idx]);
                }
            }
            for (i, item) in cards_layout.into_iter().enumerate() {
                if !seen[i] {
                    next_layout.push(item);
                }
            }
            cards_layout = next_layout;
        }

        let total_h: f32 = if cards_layout.is_empty() {
            120.0
        } else {
            cards_layout.iter().map(|(_, h)| *h).sum::<f32>()
                + gap * (cards_layout.len().saturating_sub(1) as f32)
        };

        let logical_w = w.ceil().clamp(1.0, 2048.0) as u32;
        let logical_h = total_h.ceil().clamp(1.0, 4096.0) as u32;
        let clamped_scale = scale.clamp(0.5, 4.0);
        let phys_w = (logical_w as f32 * clamped_scale).ceil().clamp(1.0, 4096.0) as u32;
        let phys_h = (logical_h as f32 * clamped_scale).ceil().clamp(1.0, 8192.0) as u32;

        let mut pixmap = Pixmap::new(phys_w, phys_h)
            .unwrap_or_else(|| Pixmap::new(344, 120).expect("fallback pixmap dimensions"));
        let mut card_rects = Vec::with_capacity(cards_layout.len());

        let bar_style = BarStyle::from_str_opt(&cfg.theme.bar_style);
        let (time_str, date_str) = local_time_and_date();
        let mut y = 0.0_f32;
        for (kind, ch) in cards_layout {
            let key = card_kind_key(kind);
            card_rects.push(CardRect {
                kind: key,
                x: 0,
                y: y.round() as i32,
                w: logical_w as i32,
                h: ch.round() as i32,
            });

            let card_phys_h = (ch * clamped_scale).ceil().clamp(1.0, 4096.0) as u32;
            let fp = card_fingerprint(
                kind,
                phys_w,
                card_phys_h,
                cfg,
                snap,
                &time_str,
                &date_str,
                bar_style,
            );

            let cache_hit = self.card_cache.get(&kind).is_some_and(|(old_fp, old_pm)| {
                *old_fp == fp && old_pm.width() == phys_w && old_pm.height() == card_phys_h
            });

            if !cache_hit {
                let mut card_pm = Pixmap::new(phys_w, card_phys_h)
                    .unwrap_or_else(|| Pixmap::new(16, 16).expect("fallback card pixmap"));
                draw_card(&mut card_pm, 0.0, 0.0, w, ch, &theme, scale);
                match kind {
                    CardKind::Header => {
                        self.draw_header(&mut card_pm, 0.0, w, pad, snap, &theme, scale)
                    }
                    CardKind::Cpu => {
                        self.draw_cpu(&mut card_pm, 0.0, w, pad, snap, &theme, bar_style, scale)
                    }
                    CardKind::Gpu(idx) => self.draw_gpu(
                        &mut card_pm,
                        0.0,
                        w,
                        pad,
                        idx,
                        snap,
                        &theme,
                        bar_style,
                        scale,
                    ),
                    CardKind::MemoryDisks => self.draw_memory_disks(
                        &mut card_pm,
                        0.0,
                        w,
                        pad,
                        cfg,
                        snap,
                        &theme,
                        bar_style,
                        scale,
                    ),
                    CardKind::ThermalsFans => {
                        self.draw_thermals_fans(&mut card_pm, 0.0, w, pad, snap, &theme, scale)
                    }
                    CardKind::Network => {
                        self.draw_network(&mut card_pm, 0.0, w, pad, snap, &theme, scale)
                    }
                    CardKind::Media => {
                        self.draw_media(&mut card_pm, 0.0, w, pad, snap, &theme, bar_style, scale)
                    }
                    CardKind::TopProcesses => {
                        self.draw_top_procs(&mut card_pm, 0.0, w, pad, snap, &theme, scale)
                    }
                }
                self.card_cache.insert(kind, (fp, card_pm));
            }

            if let Some((_, cached_pm)) = self.card_cache.get(&kind) {
                let dst_y = (y * clamped_scale).round().max(0.0) as u32;
                blit_pixmap_at(&mut pixmap, cached_pm, dst_y);
            }

            y += ch + gap;
        }

        RenderedFrame {
            pixmap,
            logical_width: logical_w,
            logical_height: logical_h,
            cards: card_rects,
        }
    }

    fn render_horizontal(
        &mut self,
        cfg: &Config,
        snap: &MetricsSnapshot,
        theme: &Theme,
        scale: f32,
    ) -> RenderedFrame {
        let m = &cfg.modules;
        let (time_str, _) = local_time_and_date();
        let mut pills: Vec<(&'static str, String, [u8; 4])> = Vec::new();
        if m.header {
            let lbl = if m.systemd_failed && snap.systemd_failed_units > 0 {
                format!("{time_str}  !{}", snap.systemd_failed_units)
            } else {
                time_str
            };
            let col = if m.systemd_failed && snap.systemd_failed_units > 0 {
                theme.crit
            } else {
                theme.text_primary
            };
            pills.push(("header", lbl, col));
        }
        if m.cpu {
            let col = theme.heat_rgba(snap.cpu.total_percent, 70.0, 90.0, theme.accent_cpu);
            pills.push(("cpu", format!("CPU {:2.0}%", snap.cpu.total_percent), col));
        }
        if m.gpu {
            if let Some(g) = snap.gpus.first() {
                let col = theme.heat_rgba(g.busy_percent, 75.0, 92.0, theme.accent_gpu);
                pills.push(("gpu", format!("GPU {:2.0}%", g.busy_percent), col));
            }
        }
        if m.memory && snap.memory.ram_total_bytes > 0 {
            let pct =
                snap.memory.ram_used_bytes as f32 / snap.memory.ram_total_bytes as f32 * 100.0;
            let col = theme.heat_rgba(pct, 75.0, 90.0, theme.accent_ram);
            pills.push(("memory_disks", format!("RAM {pct:2.0}%"), col));
        }
        if m.network {
            if let Some(n) = &snap.network {
                pills.push((
                    "network",
                    format!(
                        "↓{} ↑{}",
                        format_rate(n.rx_bytes_per_sec),
                        format_rate(n.tx_bytes_per_sec)
                    ),
                    theme.accent_net_down,
                ));
            }
        }
        if m.media {
            if let Some(med) = &snap.media {
                let short = truncate_chars(&med.title, 20, true);
                let col = if med.playing {
                    theme.accent_ram
                } else {
                    theme.text_muted
                };
                pills.push(("media", short, col));
            }
        }
        if pills.is_empty() {
            pills.push(("header", "PulseHUD".into(), theme.text_primary));
        }

        let gap = 8.0_f32;
        let h = 38.0_f32;
        let mut cursor_x = 0.0_f32;
        let mut layout = Vec::with_capacity(pills.len());
        for (kind, text, col) in pills {
            let pw = (text.chars().count() as f32 * 7.6 + 26.0).clamp(64.0, 220.0);
            layout.push((kind, text, col, cursor_x, pw));
            cursor_x += pw + gap;
        }
        let total_w = (cursor_x - gap).max(120.0);
        let logical_w = total_w.ceil().clamp(1.0, 4096.0) as u32;
        let logical_h = h.ceil() as u32;
        let clamped_scale = scale.clamp(0.5, 4.0);
        let phys_w = (logical_w as f32 * clamped_scale).ceil().clamp(1.0, 4096.0) as u32;
        let phys_h = (logical_h as f32 * clamped_scale).ceil().clamp(1.0, 512.0) as u32;

        let mut pixmap = Pixmap::new(phys_w, phys_h)
            .unwrap_or_else(|| Pixmap::new(240, 38).expect("fallback bar pixmap"));
        let mut card_rects = Vec::with_capacity(layout.len());

        for (kind, text, col, px, pw) in layout {
            draw_card(&mut pixmap, px, 0.0, pw, h, theme, scale);
            draw_dot(&mut pixmap, px + 11.0, h * 0.5, 3.0, col, scale);
            self.text.draw(
                &mut pixmap,
                px + 20.0,
                11.0,
                pw - 26.0,
                &text,
                11.0,
                theme.text_primary,
                &theme.font_mono,
                true,
                false,
                scale,
            );
            card_rects.push(CardRect {
                kind,
                x: px.round() as i32,
                y: 0,
                w: pw.round() as i32,
                h: logical_h as i32,
            });
        }

        RenderedFrame {
            pixmap,
            logical_width: logical_w,
            logical_height: logical_h,
            cards: card_rects,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_header(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        scale: f32,
    ) {
        let (time_str, date_str) = local_time_and_date();

        self.text.draw(
            pm,
            pad,
            y + 11.0,
            w * 0.55,
            &time_str,
            26.0,
            theme.text_primary,
            &theme.font_mono,
            true,
            false,
            scale,
        );
        let date_line = if snap.systemd_failed_units > 0 {
            format!("{date_str}  ·  !{} failed", snap.systemd_failed_units)
        } else {
            date_str
        };
        let date_col = if snap.systemd_failed_units > 0 {
            theme.crit
        } else {
            theme.text_muted
        };
        self.text.draw(
            pm,
            pad,
            y + 47.0,
            w * 0.55,
            &date_line,
            11.0,
            date_col,
            &theme.font_sans,
            snap.systemd_failed_units > 0,
            false,
            scale,
        );

        let right_x = w * 0.45;
        let right_w = w - right_x - pad;
        let host_line = format!("{} · {}", snap.host.hostname, snap.host.kernel);
        self.text.draw(
            pm,
            right_x,
            y + 14.0,
            right_w,
            &host_line,
            11.5,
            theme.text_primary,
            &theme.font_sans,
            true,
            true,
            scale,
        );
        let up_line = format!("up {}", format_uptime(snap.host.uptime_secs));
        self.text.draw(
            pm,
            right_x,
            y + 32.0,
            right_w,
            &up_line,
            11.0,
            theme.text_muted,
            &theme.font_mono,
            false,
            true,
            scale,
        );
        let load_line = format!(
            "load {:.2} {:.2}",
            snap.host.load_avg.0, snap.host.load_avg.1
        );
        self.text.draw(
            pm,
            right_x,
            y + 48.0,
            right_w,
            &load_line,
            10.5,
            theme.text_muted,
            &theme.font_mono,
            false,
            true,
            scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cpu(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        bar_style: BarStyle,
        scale: f32,
    ) {
        let inner_w = w - pad * 2.0;
        let pct = snap.cpu.total_percent;
        let accent = theme.heat_rgba(pct, 70.0, 90.0, theme.accent_cpu);

        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, accent, scale);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            120.0,
            "CPU",
            11.5,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );

        let mut meta = Vec::new();
        if let Some(ghz) = snap.cpu.freq_ghz {
            meta.push(format!("{ghz:.2} GHz"));
        }
        if let Some(t) = snap.hwmon.cpu_temp_c {
            meta.push(format!("{t:.0}°C"));
        }
        meta.push(format!("{pct:4.1}%"));
        let right_text = meta.join("  ");

        self.text.draw(
            pm,
            pad + 60.0,
            y + 10.0,
            inner_w - 60.0,
            &right_text,
            12.0,
            accent,
            &theme.font_mono,
            true,
            true,
            scale,
        );

        // 60s sparkline
        draw_sparkline(
            pm,
            pad,
            y + 34.0,
            inner_w,
            46.0,
            &snap.cpu_history,
            100.0,
            accent,
            true,
            scale,
        );

        // Per-core mini bar / dot grid
        draw_core_grid(
            pm,
            pad,
            y + 90.0,
            inner_w,
            30.0,
            &snap.cpu.per_core,
            theme,
            bar_style,
            scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_gpu(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        idx: usize,
        snap: &MetricsSnapshot,
        theme: &Theme,
        bar_style: BarStyle,
        scale: f32,
    ) {
        let Some(gpu) = snap.gpus.get(idx) else {
            return;
        };
        let gpu_hist = snap
            .gpu_histories
            .get(idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let inner_w = w - pad * 2.0;
        let accent = theme.heat_rgba(gpu.busy_percent, 75.0, 92.0, theme.accent_gpu);
        let title = truncate_chars(&shorten_gpu_name(&gpu.name), 22, true);

        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, accent, scale);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            150.0,
            &title,
            11.5,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );

        let mut parts = Vec::new();
        if let Some(w_val) = gpu.power_watts {
            parts.push(format!("{w_val:.1}W"));
        }
        if let Some(t) = gpu.temp_c {
            parts.push(format!("{t:.0}°C"));
        }
        parts.push(format!("{:3.0}%", gpu.busy_percent));
        self.text.draw(
            pm,
            pad + 100.0,
            y + 10.0,
            inner_w - 100.0,
            &parts.join("  "),
            12.0,
            accent,
            &theme.font_mono,
            true,
            true,
            scale,
        );

        draw_sparkline(
            pm,
            pad,
            y + 33.0,
            inner_w,
            38.0,
            gpu_hist,
            100.0,
            accent,
            true,
            scale,
        );

        // VRAM / shared memory bar
        let has_vram = gpu.vram_total_bytes > 0;
        let vram_ratio = if has_vram {
            gpu.vram_used_bytes as f32 / gpu.vram_total_bytes as f32
        } else {
            0.0
        };
        let mut left_lbl = String::from(if has_vram { "VRAM" } else { "Shared Memory" });
        if let Some(clk) = gpu.sclk_mhz {
            left_lbl.push_str(&format!("  ·  {clk} MHz"));
        }
        self.text.draw(
            pm,
            pad,
            y + 77.0,
            inner_w * 0.55,
            &left_lbl,
            10.5,
            theme.text_muted,
            &theme.font_sans,
            false,
            false,
            scale,
        );
        let vram_txt = if has_vram {
            format!(
                "{} / {}",
                format_bytes(gpu.vram_used_bytes),
                format_bytes(gpu.vram_total_bytes)
            )
        } else {
            "N/A".into()
        };
        self.text.draw(
            pm,
            pad + inner_w * 0.4,
            y + 77.0,
            inner_w * 0.6,
            &vram_txt,
            10.5,
            theme.text_primary,
            &theme.font_mono,
            false,
            true,
            scale,
        );
        draw_progress_bar(
            pm,
            pad,
            y + 96.0,
            inner_w,
            6.0,
            vram_ratio,
            theme.accent_gpu,
            theme.track_bg,
            bar_style,
            scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_memory_disks(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        cfg: &Config,
        snap: &MetricsSnapshot,
        theme: &Theme,
        bar_style: BarStyle,
        scale: f32,
    ) {
        let inner_w = w - pad * 2.0;
        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, theme.accent_ram, scale);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            145.0,
            "MEMORY & STORAGE",
            11.0,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );
        let r_rate = snap.disk_io.read_bytes_per_sec;
        let w_rate = snap.disk_io.write_bytes_per_sec;
        if r_rate >= 1024.0 || w_rate >= 1024.0 {
            let io_txt = format!("R {} · W {}", format_rate(r_rate), format_rate(w_rate));
            self.text.draw(
                pm,
                pad + 130.0,
                y + 11.0,
                inner_w - 130.0,
                &io_txt,
                9.5,
                theme.text_muted,
                &theme.font_mono,
                false,
                true,
                scale,
            );
        }

        let mut cy = y + 34.0;
        if cfg.modules.memory {
            let mem = &snap.memory;
            let ram_ratio = if mem.ram_total_bytes > 0 {
                mem.ram_used_bytes as f32 / mem.ram_total_bytes as f32
            } else {
                0.0
            };
            let ram_col = theme.heat_rgba(ram_ratio * 100.0, 75.0, 90.0, theme.accent_ram);
            self.text.draw(
                pm,
                pad,
                cy,
                80.0,
                "RAM",
                11.0,
                theme.text_primary,
                &theme.font_sans,
                true,
                false,
                scale,
            );
            let txt = format!(
                "{} / {} ({:.0}%)",
                format_bytes(mem.ram_used_bytes),
                format_bytes(mem.ram_total_bytes),
                ram_ratio * 100.0
            );
            self.text.draw(
                pm,
                pad + 50.0,
                cy,
                inner_w - 50.0,
                &txt,
                10.5,
                theme.text_primary,
                &theme.font_mono,
                false,
                true,
                scale,
            );
            draw_progress_bar(
                pm,
                pad,
                cy + 18.0,
                inner_w,
                7.0,
                ram_ratio,
                ram_col,
                theme.track_bg,
                bar_style,
                scale,
            );
            cy += 36.0;

            if mem.swap_total_bytes > 0 {
                let swap_ratio = mem.swap_used_bytes as f32 / mem.swap_total_bytes as f32;
                self.text.draw(
                    pm,
                    pad,
                    cy,
                    80.0,
                    "Swap",
                    10.5,
                    theme.text_muted,
                    &theme.font_sans,
                    false,
                    false,
                    scale,
                );
                let stxt = format!(
                    "{} / {}",
                    format_bytes(mem.swap_used_bytes),
                    format_bytes(mem.swap_total_bytes)
                );
                self.text.draw(
                    pm,
                    pad + 50.0,
                    cy,
                    inner_w - 50.0,
                    &stxt,
                    10.5,
                    theme.text_muted,
                    &theme.font_mono,
                    false,
                    true,
                    scale,
                );
                draw_progress_bar(
                    pm,
                    pad,
                    cy + 16.0,
                    inner_w,
                    5.0,
                    swap_ratio,
                    theme.accent_cpu,
                    theme.track_bg,
                    bar_style,
                    scale,
                );
                cy += 28.0;
            }
        }

        if cfg.modules.disks {
            for d in &snap.disks {
                let ratio = if d.total_bytes > 0 {
                    d.used_bytes as f32 / d.total_bytes as f32
                } else {
                    0.0
                };
                let col = theme.heat_rgba(ratio * 100.0, 80.0, 92.0, theme.accent_cpu);
                self.text.draw(
                    pm,
                    pad,
                    cy,
                    90.0,
                    &d.mount,
                    10.5,
                    theme.text_muted,
                    &theme.font_mono,
                    false,
                    false,
                    scale,
                );
                let dtxt = format!(
                    "{} / {} ({:.0}%)",
                    format_bytes(d.used_bytes),
                    format_bytes(d.total_bytes),
                    ratio * 100.0
                );
                self.text.draw(
                    pm,
                    pad + 70.0,
                    cy,
                    inner_w - 70.0,
                    &dtxt,
                    10.5,
                    theme.text_primary,
                    &theme.font_mono,
                    false,
                    true,
                    scale,
                );
                draw_progress_bar(
                    pm,
                    pad,
                    cy + 16.0,
                    inner_w,
                    5.0,
                    ratio,
                    col,
                    theme.track_bg,
                    bar_style,
                    scale,
                );
                cy += 30.0;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_thermals_fans(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        scale: f32,
    ) {
        let inner_w = w - pad * 2.0;
        let max_t = snap
            .hwmon
            .temps
            .iter()
            .map(|t| t.celsius)
            .fold(0.0_f32, f32::max);
        let dot_col = theme.heat_rgba(max_t, 70.0, 85.0, theme.accent_ram);

        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, dot_col, scale);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            200.0,
            "THERMALS & FANS",
            11.0,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );

        let col_gap = 8.0_f32;
        let pill_w = (inner_w - col_gap) * 0.5;
        let mut cy = y + 34.0;

        let temps = curated_temps(&snap.hwmon.temps);
        for (i, (label, celsius)) in temps.iter().enumerate() {
            let col = i % 2;
            let row = i / 2;
            let px = pad + col as f32 * (pill_w + col_gap);
            let py = cy + row as f32 * 28.0;
            fill_rounded_rect(pm, px, py, pill_w, 23.0, 7.0, theme.pill_bg, scale);

            let tcol = theme.heat_rgba(*celsius, 68.0, 82.0, theme.text_primary);
            self.text.draw(
                pm,
                px + 8.0,
                py + 4.5,
                pill_w * 0.55,
                label,
                10.5,
                theme.text_muted,
                &theme.font_sans,
                false,
                false,
                scale,
            );
            self.text.draw(
                pm,
                px + pill_w * 0.4,
                py + 4.0,
                pill_w * 0.6 - 8.0,
                &format!("{celsius:.0}°C"),
                11.0,
                tcol,
                &theme.font_mono,
                true,
                true,
                scale,
            );
        }

        let temp_rows = temps.len().div_ceil(2);
        cy += temp_rows as f32 * 28.0;

        if !snap.hwmon.fans.is_empty() {
            cy += 4.0;
            for (i, fan) in snap.hwmon.fans.iter().enumerate() {
                let col = i % 2;
                let row = i / 2;
                let px = pad + col as f32 * (pill_w + col_gap);
                let py = cy + row as f32 * 26.0;
                fill_rounded_rect(pm, px, py, pill_w, 22.0, 7.0, theme.pill_bg, scale);

                let short_lbl = truncate_chars(&fan.label, 10, false);
                self.text.draw(
                    pm,
                    px + 8.0,
                    py + 4.0,
                    pill_w * 0.52,
                    &short_lbl,
                    10.0,
                    theme.text_muted,
                    &theme.font_sans,
                    false,
                    false,
                    scale,
                );
                self.text.draw(
                    pm,
                    px + pill_w * 0.35,
                    py + 3.5,
                    pill_w * 0.65 - 8.0,
                    &format!("{} RPM", fan.rpm),
                    10.5,
                    theme.accent_cpu,
                    &theme.font_mono,
                    true,
                    true,
                    scale,
                );
            }
            let fan_rows = snap.hwmon.fans.len().div_ceil(2);
            cy += fan_rows as f32 * 26.0;
        }

        // Battery / USB-C PD line
        if snap.hwmon.battery.is_some() || snap.hwmon.usbc_watts.is_some() {
            cy += 4.0;
            let mut left = String::new();
            let mut right = String::new();
            if let Some(bat) = &snap.hwmon.battery {
                left = format!("Battery {}% ({})", bat.percent, bat.status);
                if let Some(pw) = bat.power_watts {
                    if pw >= 0.1 {
                        right = format!("{pw:.1}W");
                    }
                }
            }
            if let Some(usbc) = snap.hwmon.usbc_watts {
                if left.is_empty() {
                    left = "USB-C PD".into();
                }
                if right.is_empty() {
                    right = format!("PD {usbc:.0}W");
                } else {
                    right.push_str(&format!(" · PD {usbc:.0}W"));
                }
            }
            self.text.draw(
                pm,
                pad + 2.0,
                cy,
                inner_w * 0.65,
                &left,
                10.5,
                theme.text_muted,
                &theme.font_sans,
                false,
                false,
                scale,
            );
            self.text.draw(
                pm,
                pad + inner_w * 0.45,
                cy,
                inner_w * 0.55,
                &right,
                10.5,
                theme.text_primary,
                &theme.font_mono,
                true,
                true,
                scale,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_media(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        bar_style: BarStyle,
        scale: f32,
    ) {
        let Some(media) = &snap.media else {
            return;
        };
        let inner_w = w - pad * 2.0;
        let dot_col = if media.playing {
            theme.accent_ram
        } else {
            theme.text_muted
        };
        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, dot_col, scale);
        let title = truncate_chars(&media.title, 34, true);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            inner_w - 65.0,
            &title,
            11.5,
            theme.text_primary,
            &theme.font_sans,
            true,
            false,
            scale,
        );
        self.text.draw(
            pm,
            pad + inner_w - 58.0,
            y + 11.5,
            58.0,
            if media.playing { "PLAY" } else { "PAUSE" },
            9.5,
            dot_col,
            &theme.font_mono,
            true,
            true,
            scale,
        );
        let subtitle = if media.artist.is_empty() {
            media.player.clone()
        } else {
            truncate_chars(&media.artist, 38, true)
        };
        self.text.draw(
            pm,
            pad + 2.0,
            y + 31.0,
            inner_w - 4.0,
            &subtitle,
            10.0,
            theme.text_muted,
            &theme.font_sans,
            false,
            false,
            scale,
        );
        if let Some(progress) = media.progress {
            draw_progress_bar(
                pm,
                pad,
                y + 52.0,
                inner_w,
                5.0,
                progress,
                dot_col,
                theme.track_bg,
                bar_style,
                scale,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_network(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        scale: f32,
    ) {
        let Some(net) = &snap.network else {
            return;
        };
        let inner_w = w - pad * 2.0;

        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, theme.accent_net_down, scale);
        let kind = if net.is_wifi { "WI-FI" } else { "ETH" };
        let mut title = format!("{kind} · {}", net.interface);
        if let Some(dbm) = net.signal_dbm {
            title.push_str(&format!(" ({dbm} dBm)"));
        } else if let Some(mbps) = net.link_speed_mbps {
            if mbps >= 1000 {
                title.push_str(&format!(" ({:.0}G)", mbps as f32 / 1000.0));
            } else {
                title.push_str(&format!(" ({mbps}M)"));
            }
        }
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            inner_w * 0.6,
            &title,
            11.0,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );
        if let Some(ip) = &net.ipv4 {
            self.text.draw(
                pm,
                pad + inner_w * 0.45,
                y + 11.0,
                inner_w * 0.55,
                ip,
                10.5,
                theme.text_muted,
                &theme.font_mono,
                false,
                true,
                scale,
            );
        }

        // Dual sparkline (scaled to max of rx/tx history, min 128 KB/s)
        let max_rx = snap.net_rx_history.iter().copied().fold(0.0_f32, f32::max);
        let max_tx = snap.net_tx_history.iter().copied().fold(0.0_f32, f32::max);
        let scale_max = max_rx.max(max_tx).max(128.0 * 1024.0);

        draw_sparkline(
            pm,
            pad,
            y + 34.0,
            inner_w,
            40.0,
            &snap.net_rx_history,
            scale_max,
            theme.accent_net_down,
            true,
            scale,
        );
        draw_sparkline(
            pm,
            pad,
            y + 34.0,
            inner_w,
            40.0,
            &snap.net_tx_history,
            scale_max,
            theme.accent_net_up,
            false,
            scale,
        );

        let down_txt = format!("↓ {}", format_rate(net.rx_bytes_per_sec));
        let up_txt = format!("↑ {}", format_rate(net.tx_bytes_per_sec));
        self.text.draw(
            pm,
            pad,
            y + 81.0,
            inner_w * 0.5,
            &down_txt,
            11.5,
            theme.accent_net_down,
            &theme.font_mono,
            true,
            false,
            scale,
        );
        self.text.draw(
            pm,
            pad + inner_w * 0.5,
            y + 81.0,
            inner_w * 0.5,
            &up_txt,
            11.5,
            theme.accent_net_up,
            &theme.font_mono,
            true,
            true,
            scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_procs(
        &mut self,
        pm: &mut Pixmap,
        y: f32,
        w: f32,
        pad: f32,
        snap: &MetricsSnapshot,
        theme: &Theme,
        scale: f32,
    ) {
        let inner_w = w - pad * 2.0;
        draw_dot(pm, pad + 4.0, y + 19.0, 3.5, theme.text_muted, scale);
        self.text.draw(
            pm,
            pad + 13.0,
            y + 11.0,
            160.0,
            "TOP PROCESSES",
            11.0,
            theme.text_muted,
            &theme.font_sans,
            true,
            false,
            scale,
        );

        let mut cy = y + 34.0;
        for proc_entry in &snap.top_processes {
            let name = truncate_chars(&proc_entry.name, 18, true);
            self.text.draw(
                pm,
                pad,
                cy,
                inner_w * 0.52,
                &name,
                10.5,
                theme.text_primary,
                &theme.font_sans,
                false,
                false,
                scale,
            );
            let stats = format!(
                "{:5.1}%  {:>5.0}M",
                proc_entry.cpu_percent, proc_entry.mem_mb
            );
            let col = theme.heat_rgba(proc_entry.cpu_percent, 40.0, 80.0, theme.text_muted);
            self.text.draw(
                pm,
                pad + inner_w * 0.45,
                cy,
                inner_w * 0.55,
                &stats,
                10.5,
                col,
                &theme.font_mono,
                false,
                true,
                scale,
            );
            cy += 21.0;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CardKind {
    Header,
    Cpu,
    Gpu(usize),
    MemoryDisks,
    ThermalsFans,
    Network,
    Media,
    TopProcesses,
}

fn card_kind_key(kind: CardKind) -> &'static str {
    match kind {
        CardKind::Header => "header",
        CardKind::Cpu => "cpu",
        CardKind::Gpu(_) => "gpu",
        CardKind::MemoryDisks => "memory_disks",
        CardKind::ThermalsFans => "thermals_fans",
        CardKind::Network => "network",
        CardKind::Media => "media",
        CardKind::TopProcesses => "top_processes",
    }
}

fn blit_pixmap_at(dst: &mut Pixmap, src: &Pixmap, dst_y: u32) {
    let dw = dst.width() as usize;
    let dh = dst.height() as usize;
    let sw = src.width() as usize;
    let sh = src.height() as usize;
    let row_bytes = sw.min(dw) * 4;
    let dst_stride = dw * 4;
    let src_stride = sw * 4;
    let dst_data = dst.data_mut();
    let src_data = src.data();
    for r in 0..sh {
        let dy = dst_y as usize + r;
        if dy >= dh {
            break;
        }
        let d_off = dy * dst_stride;
        let s_off = r * src_stride;
        dst_data[d_off..d_off + row_bytes].copy_from_slice(&src_data[s_off..s_off + row_bytes]);
    }
}

#[allow(clippy::too_many_arguments)]
fn card_fingerprint(
    kind: CardKind,
    phys_w: u32,
    phys_h: u32,
    cfg: &Config,
    snap: &MetricsSnapshot,
    time_str: &str,
    date_str: &str,
    bar_style: BarStyle,
) -> u64 {
    let mut h = DefaultHasher::new();
    kind.hash(&mut h);
    phys_w.hash(&mut h);
    phys_h.hash(&mut h);
    cfg.theme.card_bg.hash(&mut h);
    cfg.theme.card_border.hash(&mut h);
    cfg.theme.accent_cpu.hash(&mut h);
    cfg.theme.accent_gpu.hash(&mut h);
    cfg.theme.accent_ram.hash(&mut h);
    cfg.theme.card_radius.to_bits().hash(&mut h);
    cfg.theme.font_scale.to_bits().hash(&mut h);
    std::mem::discriminant(&bar_style).hash(&mut h);

    match kind {
        CardKind::Header => {
            time_str.hash(&mut h);
            date_str.hash(&mut h);
            snap.host.hostname.hash(&mut h);
            snap.host.kernel.hash(&mut h);
            (snap.host.uptime_secs / 60).hash(&mut h);
            format!("{:.2} {:.2}", snap.host.load_avg.0, snap.host.load_avg.1).hash(&mut h);
            snap.systemd_failed_units.hash(&mut h);
        }
        CardKind::Cpu => {
            snap.cpu.total_percent.to_bits().hash(&mut h);
            snap.cpu.freq_ghz.map(f32::to_bits).hash(&mut h);
            snap.hwmon.cpu_temp_c.map(f32::to_bits).hash(&mut h);
            for &c in &snap.cpu.per_core {
                c.to_bits().hash(&mut h);
            }
            for &v in &snap.cpu_history {
                v.to_bits().hash(&mut h);
            }
        }
        CardKind::Gpu(idx) => {
            if let Some(g) = snap.gpus.get(idx) {
                g.name.hash(&mut h);
                g.busy_percent.to_bits().hash(&mut h);
                g.vram_used_bytes.hash(&mut h);
                g.vram_total_bytes.hash(&mut h);
                g.sclk_mhz.hash(&mut h);
                g.temp_c.map(f32::to_bits).hash(&mut h);
                g.power_watts.map(f32::to_bits).hash(&mut h);
            }
            if let Some(hist) = snap.gpu_histories.get(idx) {
                for &v in hist {
                    v.to_bits().hash(&mut h);
                }
            }
        }
        CardKind::MemoryDisks => {
            snap.memory.ram_used_bytes.hash(&mut h);
            snap.memory.ram_total_bytes.hash(&mut h);
            snap.memory.swap_used_bytes.hash(&mut h);
            snap.memory.swap_total_bytes.hash(&mut h);
            (snap.disk_io.read_bytes_per_sec as u64 / 1024).hash(&mut h);
            (snap.disk_io.write_bytes_per_sec as u64 / 1024).hash(&mut h);
            for d in &snap.disks {
                d.mount.hash(&mut h);
                (d.used_bytes / 1_048_576).hash(&mut h);
                (d.total_bytes / 1_048_576).hash(&mut h);
            }
        }
        CardKind::ThermalsFans => {
            for t in &snap.hwmon.temps {
                t.label.hash(&mut h);
                (t.celsius.round() as i32).hash(&mut h);
            }
            for f in &snap.hwmon.fans {
                f.label.hash(&mut h);
                f.rpm.hash(&mut h);
            }
            snap.hwmon.usbc_watts.map(|w| w.round() as i32).hash(&mut h);
            if let Some(b) = &snap.hwmon.battery {
                b.percent.hash(&mut h);
                b.status.hash(&mut h);
            }
        }
        CardKind::Network => {
            if let Some(n) = &snap.network {
                n.interface.hash(&mut h);
                n.ipv4.hash(&mut h);
                n.signal_dbm.hash(&mut h);
                n.link_speed_mbps.hash(&mut h);
                (n.rx_bytes_per_sec as u64).hash(&mut h);
                (n.tx_bytes_per_sec as u64).hash(&mut h);
            }
            for &v in &snap.net_rx_history {
                v.to_bits().hash(&mut h);
            }
            for &v in &snap.net_tx_history {
                v.to_bits().hash(&mut h);
            }
        }
        CardKind::Media => {
            if let Some(m) = &snap.media {
                m.title.hash(&mut h);
                m.artist.hash(&mut h);
                m.playing.hash(&mut h);
                m.progress.map(|p| (p * 100.0).round() as u32).hash(&mut h);
            }
        }
        CardKind::TopProcesses => {
            for p in &snap.top_processes {
                p.pid.hash(&mut h);
                p.name.hash(&mut h);
                (p.cpu_percent * 10.0).round().to_bits().hash(&mut h);
                p.mem_mb.round().to_bits().hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Formats current local wall-clock time (`HH:MM`) and date (`Mon, 15 Dec`) via `localtime_r`.
fn local_time_and_date() -> (String, String) {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // SAFETY: `time(null)` is thread-safe, `tm` is zero-initialized POD, and `localtime_r`
    // is the reentrant POSIX variant; its return pointer is checked for null before reading `tm`.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return ("--:--".into(), "".into());
        }
        let time_str = format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
        let wday = DAYS.get(tm.tm_wday as usize).copied().unwrap_or("???");
        let mon = MONTHS.get(tm.tm_mon as usize).copied().unwrap_or("???");
        let date_str = format!("{wday}, {:02} {mon}", tm.tm_mday);
        (time_str, date_str)
    }
}

/// Safely truncates a UTF-8 string by Unicode scalar count (never slices mid-codepoint).
pub fn truncate_chars(s: &str, max_chars: usize, ellipsis: bool) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if ellipsis && max_chars > 1 {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    } else {
        s.chars().take(max_chars).collect()
    }
}

/// Converts premultiplied RGBA (`tiny-skia`) to Wayland `ARGB8888` (premultiplied BGRA little-endian).
pub fn blit_rgba_to_argb8888(src: &[u8], dst: &mut [u8]) {
    let (src_px, _) = src.as_chunks::<4>();
    let (dst_px, _) = dst.as_chunks_mut::<4>();
    for (s, d) in src_px.iter().zip(dst_px.iter_mut()) {
        d[0] = s[2]; // B
        d[1] = s[1]; // G
        d[2] = s[0]; // R
        d[3] = s[3]; // A
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_chars_handles_multibyte_utf8() {
        assert_eq!(truncate_chars("firefox", 18, true), "firefox");
        // 19 accented chars — byte slicing at 17 would panic!
        let spanish = "aplicación_número_único";
        let t = truncate_chars(spanish, 18, true);
        assert_eq!(t.chars().count(), 18);
        assert!(t.ends_with('…'));

        let emoji = "🔥🚀✨🎉🔥🚀✨🎉🔥🚀✨";
        let f = truncate_chars(emoji, 10, false);
        assert_eq!(f.chars().count(), 10);
    }
}
