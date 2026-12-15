use crate::config::{parse_hex_color, ThemeConfig};
use tiny_skia::Color;

#[derive(Debug, Clone)]
pub struct Theme {
    pub card_bg: Color,
    pub card_border: Color,
    pub track_bg: Color,
    pub pill_bg: Color,
    pub text_primary: [u8; 4],
    pub text_muted: [u8; 4],
    pub accent_cpu: [u8; 4],
    pub accent_gpu: [u8; 4],
    pub accent_ram: [u8; 4],
    pub accent_net_down: [u8; 4],
    pub accent_net_up: [u8; 4],
    pub warn: [u8; 4],
    pub crit: [u8; 4],
    pub font_sans: String,
    pub font_mono: String,
    pub card_radius: f32,
    pub card_gap: f32,
}

impl Theme {
    pub fn from_config(cfg: &ThemeConfig) -> Self {
        Self {
            card_bg: rgba_to_color(parse_hex_color(&cfg.card_bg)),
            card_border: rgba_to_color(parse_hex_color(&cfg.card_border)),
            track_bg: rgba_to_color(parse_hex_color(&cfg.track_bg)),
            pill_bg: rgba_to_color(parse_hex_color(&cfg.pill_bg)),
            text_primary: parse_hex_color(&cfg.text_primary),
            text_muted: parse_hex_color(&cfg.text_muted),
            accent_cpu: parse_hex_color(&cfg.accent_cpu),
            accent_gpu: parse_hex_color(&cfg.accent_gpu),
            accent_ram: parse_hex_color(&cfg.accent_ram),
            accent_net_down: parse_hex_color(&cfg.accent_net_down),
            accent_net_up: parse_hex_color(&cfg.accent_net_up),
            warn: parse_hex_color(&cfg.warn),
            crit: parse_hex_color(&cfg.crit),
            font_sans: cfg.font_sans.clone(),
            font_mono: cfg.font_mono.clone(),
            card_radius: cfg.card_radius,
            card_gap: cfg.card_gap,
        }
    }

    pub fn heat_rgba(&self, val: f32, warn_at: f32, crit_at: f32, normal: [u8; 4]) -> [u8; 4] {
        if val >= crit_at {
            self.crit
        } else if val >= warn_at {
            self.warn
        } else {
            normal
        }
    }
}

pub fn rgba_to_color(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

pub fn with_alpha(c: [u8; 4], alpha: u8) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], alpha)
}
