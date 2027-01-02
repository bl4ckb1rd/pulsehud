use anyhow::{Context, Result};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: WindowConfig,
    pub theme: ThemeConfig,
    pub modules: ModulesConfig,
    pub actions: ActionsConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionsConfig {
    /// Optional command run when clicking CPU / Top Processes (when `click_through = false`).
    pub cpu_cmd: Option<String>,
    /// Optional command run when clicking a GPU card (when `click_through = false`).
    pub gpu_cmd: Option<String>,
    /// Copy active IPv4 address via `wl-copy` when clicking the Network card.
    pub net_copy_ip: bool,
}

impl Default for ActionsConfig {
    fn default() -> Self {
        Self {
            cpu_cmd: None,
            gpu_cmd: None,
            net_copy_ip: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub width: u32,
    pub margin_top: i32,
    pub margin_right: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
    /// One of: "top-right", "top-left", "bottom-right", "bottom-left"
    pub anchor: String,
    /// One of: "bottom", "background", "top", "overlay"
    pub layer: String,
    /// One of: "vertical" (default) | "horizontal"
    pub layout: String,
    /// "all" (every connected monitor), "focused", or comma-separated output names (e.g. "DP-1,eDP-1")
    pub outputs: String,
    pub click_through: bool,
    pub blur: bool,
    pub tray: bool,
    pub refresh_ms: u64,
    /// Optional explicit scale override (None = follow compositor scale)
    pub scale: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub card_bg: String,
    pub card_border: String,
    pub track_bg: String,
    pub pill_bg: String,
    pub text_primary: String,
    pub text_muted: String,
    pub accent_cpu: String,
    pub accent_gpu: String,
    pub accent_ram: String,
    pub accent_net_down: String,
    pub accent_net_up: String,
    pub warn: String,
    pub crit: String,
    pub font_sans: String,
    pub font_mono: String,
    pub card_radius: f32,
    pub card_gap: f32,
    /// One of: "bars" (default) | "cli"
    pub bar_style: String,
    /// Global text scale multiplier (clamped to 0.7..=1.8)
    pub font_scale: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModulesConfig {
    pub header: bool,
    pub cpu: bool,
    pub gpu: bool,
    /// Empty = auto-select single primary GPU; `["all"]` = all GPUs; or list of GPU IDs (e.g. `["nvidia:0", "intel:card0"]`)
    pub gpu_select: Vec<String>,
    pub memory: bool,
    pub disks: bool,
    pub thermals_fans: bool,
    pub network: bool,
    pub media: bool,
    pub systemd_failed: bool,
    pub top_processes: bool,
    pub top_processes_count: usize,
    pub disk_mounts: Vec<String>,
    pub net_interface: Option<String>,
    /// Optional custom card order (e.g. `["header", "cpu", "gpu", "memory_disks", "thermals_fans", "network", "top_processes"]`).
    pub order: Vec<String>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 344,
            margin_top: 44,
            margin_right: 20,
            margin_bottom: 20,
            margin_left: 20,
            anchor: "top-right".into(),
            layer: "bottom".into(),
            layout: "vertical".into(),
            outputs: "all".into(),
            click_through: true,
            blur: true,
            tray: true,
            refresh_ms: 1000,
            scale: None,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            card_bg: "#0f141cc4".into(),
            card_border: "#ffffff1e".into(),
            track_bg: "#ffffff14".into(),
            pill_bg: "#ffffff0e".into(),
            text_primary: "#edf2fa".into(),
            text_muted: "#8c9bb3".into(),
            accent_cpu: "#38bdf8".into(),
            accent_gpu: "#a78bfa".into(),
            accent_ram: "#34d399".into(),
            accent_net_down: "#38bdf8".into(),
            accent_net_up: "#f472b6".into(),
            warn: "#f59e0b".into(),
            crit: "#fb7185".into(),
            font_sans: "Noto Sans".into(),
            font_mono: "JetBrains Mono".into(),
            card_radius: 14.0,
            card_gap: 10.0,
            bar_style: "bars".into(),
            font_scale: 1.0,
        }
    }
}

impl Default for ModulesConfig {
    fn default() -> Self {
        Self {
            header: true,
            cpu: true,
            gpu: true,
            gpu_select: Vec::new(),
            memory: true,
            disks: true,
            thermals_fans: true,
            network: true,
            media: false,
            systemd_failed: true,
            top_processes: true,
            top_processes_count: 4,
            disk_mounts: vec!["/".into(), "/home".into()],
            net_interface: None,
            order: Vec::new(),
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("pulsehud").join("config.toml");
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home)
            .join(".config")
            .join("pulsehud")
            .join("config.toml")
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let mut cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML at {}", path.display()))?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Clamps user-supplied numeric values to safe bounds so malformed configs
    /// cannot cause excessive memory allocation or rendering panics.
    pub fn sanitize(&mut self) {
        self.window.width = self.window.width.clamp(220, 800);
        self.window.margin_top = self.window.margin_top.clamp(-100, 1000);
        self.window.margin_right = self.window.margin_right.clamp(-100, 1000);
        self.window.margin_bottom = self.window.margin_bottom.clamp(-100, 1000);
        self.window.margin_left = self.window.margin_left.clamp(-100, 1000);
        self.window.refresh_ms = self.window.refresh_ms.clamp(200, 60_000);
        if let Some(ref mut s) = self.window.scale {
            if !s.is_finite() {
                *s = 1.0;
            }
            *s = s.clamp(0.5, 4.0);
        }
        if !self.theme.card_radius.is_finite() {
            self.theme.card_radius = 14.0;
        }
        self.theme.card_radius = self.theme.card_radius.clamp(0.0, 32.0);
        if !self.theme.card_gap.is_finite() {
            self.theme.card_gap = 10.0;
        }
        self.theme.card_gap = self.theme.card_gap.clamp(0.0, 40.0);
        if self.window.layout.eq_ignore_ascii_case("horizontal") {
            self.window.layout = "horizontal".into();
        } else {
            self.window.layout = "vertical".into();
        }
        if self.theme.bar_style.eq_ignore_ascii_case("cli") {
            self.theme.bar_style = "cli".into();
        } else {
            self.theme.bar_style = "bars".into();
        }
        if !self.theme.font_scale.is_finite() {
            self.theme.font_scale = 1.0;
        }
        self.theme.font_scale = self.theme.font_scale.clamp(0.7, 1.8);
        self.modules.top_processes_count = self.modules.top_processes_count.clamp(1, 20);
        if self.modules.gpu_select.len() > 16 {
            self.modules.gpu_select.truncate(16);
        }
        if self.modules.disk_mounts.len() > 16 {
            self.modules.disk_mounts.truncate(16);
        }
        if self.modules.order.len() > 16 {
            self.modules.order.truncate(16);
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create config dir {}", parent.display()))?;
        }
        let content = toml::to_string_pretty(self).context("failed to serialize config")?;
        // Atomic write with exclusive creation (O_CREAT|O_EXCL, 0600) to prevent symlink/TOCTOU races
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.toml");
        let tmp_path = path.with_file_name(format!(".{file_name}.{pid}.{nanos}.tmp"));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp config at {}", tmp_path.display()))?;
        f.write_all(content.as_bytes())
            .with_context(|| format!("failed to write temp config to {}", tmp_path.display()))?;
        f.sync_all().ok();
        drop(f);
        std::fs::rename(&tmp_path, path)
            .with_context(|| format!("failed to atomically replace {}", path.display()))?;
        Ok(())
    }
}

impl ThemeConfig {
    pub fn preset(name: &str) -> Self {
        match name {
            "nord" => Self {
                card_bg: "#242933cc".into(),
                card_border: "#d8dee926".into(),
                track_bg: "#d8dee918".into(),
                pill_bg: "#d8dee910".into(),
                text_primary: "#eceff4".into(),
                text_muted: "#9aa5b8".into(),
                accent_cpu: "#88c0d0".into(),
                accent_gpu: "#b48ead".into(),
                accent_ram: "#a3be8c".into(),
                accent_net_down: "#81a1c1".into(),
                accent_net_up: "#d08770".into(),
                warn: "#ebcb8b".into(),
                crit: "#bf616a".into(),
                ..Self::default()
            },
            "catppuccin" => Self {
                card_bg: "#181825cc".into(),
                card_border: "#cdd6f41e".into(),
                track_bg: "#cdd6f414".into(),
                pill_bg: "#cdd6f40e".into(),
                text_primary: "#cdd6f4".into(),
                text_muted: "#9399b2".into(),
                accent_cpu: "#89dceb".into(),
                accent_gpu: "#cba6f7".into(),
                accent_ram: "#a6e3a1".into(),
                accent_net_down: "#89b4fa".into(),
                accent_net_up: "#f5c2e7".into(),
                warn: "#f9e2af".into(),
                crit: "#f38ba8".into(),
                ..Self::default()
            },
            "minimal" => Self {
                card_bg: "#0a0e1466".into(),
                card_border: "#ffffff12".into(),
                track_bg: "#ffffff12".into(),
                pill_bg: "#ffffff0a".into(),
                ..Self::default()
            },
            "tokyo_night" => Self {
                card_bg: "#1a1b26cc".into(),
                card_border: "#a9b1d624".into(),
                track_bg: "#a9b1d618".into(),
                pill_bg: "#a9b1d610".into(),
                text_primary: "#c0caf5".into(),
                text_muted: "#7aa2f7".into(),
                accent_cpu: "#7dcfff".into(),
                accent_gpu: "#bb9af7".into(),
                accent_ram: "#9ece6a".into(),
                accent_net_down: "#7aa2f7".into(),
                accent_net_up: "#f7768e".into(),
                warn: "#e0af68".into(),
                crit: "#f7768e".into(),
                ..Self::default()
            },
            "gruvbox" => Self {
                card_bg: "#282828d1".into(),
                card_border: "#ebdbb222".into(),
                track_bg: "#ebdbb218".into(),
                pill_bg: "#ebdbb210".into(),
                text_primary: "#ebdbb2".into(),
                text_muted: "#a89984".into(),
                accent_cpu: "#83a598".into(),
                accent_gpu: "#d3869b".into(),
                accent_ram: "#b8bb26".into(),
                accent_net_down: "#8ec07c".into(),
                accent_net_up: "#fe8019".into(),
                warn: "#fabd2f".into(),
                crit: "#fb4934".into(),
                ..Self::default()
            },
            "rose_pine" => Self {
                card_bg: "#191724d1".into(),
                card_border: "#e0def422".into(),
                track_bg: "#e0def418".into(),
                pill_bg: "#e0def410".into(),
                text_primary: "#e0def4".into(),
                text_muted: "#908caa".into(),
                accent_cpu: "#9ccfd8".into(),
                accent_gpu: "#c4a7e7".into(),
                accent_ram: "#31748f".into(),
                accent_net_down: "#9ccfd8".into(),
                accent_net_up: "#ebbcba".into(),
                warn: "#f6c177".into(),
                crit: "#eb6f92".into(),
                ..Self::default()
            },
            "dracula" => Self {
                card_bg: "#282a36cc".into(),
                card_border: "#f8f8f220".into(),
                track_bg: "#f8f8f216".into(),
                pill_bg: "#f8f8f20e".into(),
                text_primary: "#f8f8f2".into(),
                text_muted: "#94a3c8".into(),
                accent_cpu: "#8be9fd".into(),
                accent_gpu: "#bd93f9".into(),
                accent_ram: "#50fa7b".into(),
                accent_net_down: "#8be9fd".into(),
                accent_net_up: "#ff79c6".into(),
                warn: "#f1fa8c".into(),
                crit: "#ff5555".into(),
                ..Self::default()
            },
            _ => Self::default(), // "obsidian"
        }
    }

    pub fn preset_preserving_style(&self, name: &str) -> Self {
        let mut next = Self::preset(name);
        next.bar_style = self.bar_style.clone();
        next.font_scale = self.font_scale;
        next
    }

    pub fn set_card_opacity(&mut self, alpha: u8) {
        let [r, g, b, _] = parse_hex_color(&self.card_bg);
        self.card_bg = format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}");
    }

    pub fn card_opacity(&self) -> u8 {
        parse_hex_color(&self.card_bg)[3]
    }

    pub fn detected_preset_index(&self) -> Option<usize> {
        let rgb = &parse_hex_color(&self.card_bg)[..3];
        let presets = [
            "obsidian",
            "nord",
            "catppuccin",
            "minimal",
            "tokyo_night",
            "gruvbox",
            "rose_pine",
            "dracula",
        ];
        presets.iter().position(|name| {
            let p = Self::preset(name);
            &parse_hex_color(&p.card_bg)[..3] == rgb
        })
    }
}

pub struct ConfigWatcher {
    _watcher: Option<RecommendedWatcher>,
    dirty: Arc<AtomicBool>,
    path: PathBuf,
}

impl ConfigWatcher {
    pub fn new(path: PathBuf) -> Self {
        let dirty = Arc::new(AtomicBool::new(false));
        let dirty_clone = dirty.clone();
        let watch_target = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let file_name = path.file_name().map(|s| s.to_os_string());

        let watcher = if watch_target.exists() {
            let mut w = notify::recommended_watcher(move |res: notify::Result<Event>| {
                if let Ok(ev) = res {
                    // Ignore read/open/close access events so reading config.toml never triggers a reload loop
                    let is_write = matches!(ev.kind, EventKind::Modify(_) | EventKind::Create(_));
                    if !is_write {
                        return;
                    }
                    let matches = match &file_name {
                        Some(name) => ev.paths.iter().any(|p| p.file_name() == Some(name)),
                        None => true,
                    };
                    if matches {
                        dirty_clone.store(true, Ordering::Relaxed);
                    }
                }
            })
            .ok();
            if let Some(ref mut watcher) = w {
                let _ = watcher.watch(&watch_target, RecursiveMode::NonRecursive);
            }
            w
        } else {
            None
        };

        Self {
            _watcher: watcher,
            dirty,
            path,
        }
    }

    pub fn take_reloaded(&self) -> Option<Config> {
        if self.dirty.swap(false, Ordering::Relaxed) {
            match Config::load_or_default(&self.path) {
                Ok(cfg) => return Some(cfg),
                Err(e) => eprintln!("[pulsehud] config reload error: {e:#}"),
            }
        }
        None
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into `[r, g, b, a]`.
pub fn parse_hex_color(hex: &str) -> [u8; 4] {
    let s = hex.trim().trim_start_matches('#');
    if !s.is_ascii() {
        return [255, 255, 255, 255];
    }
    let bytes = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    match s.len() {
        6 => {
            if let (Some(r), Some(g), Some(b)) = (bytes(0), bytes(2), bytes(4)) {
                return [r, g, b, 255];
            }
        }
        8 => {
            if let (Some(r), Some(g), Some(b), Some(a)) = (bytes(0), bytes(2), bytes(4), bytes(6)) {
                return [r, g, b, a];
            }
        }
        _ => {}
    }
    [255, 255, 255, 255]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn parse_hex_color_handles_malformed_and_utf8() {
        assert_eq!(parse_hex_color("#38bdf8"), [0x38, 0xbd, 0xf8, 0xff]);
        assert_eq!(parse_hex_color("#0f141cc4"), [0x0f, 0x14, 0x1c, 0xc4]);
        // Multi-byte UTF-8 with byte lengths 6 and 8 must never panic
        assert_eq!(parse_hex_color("ééé"), [255, 255, 255, 255]);
        assert_eq!(parse_hex_color("ññññ"), [255, 255, 255, 255]);
        assert_eq!(parse_hex_color("🔥🚀"), [255, 255, 255, 255]);
        assert_eq!(parse_hex_color(""), [255, 255, 255, 255]);
        assert_eq!(parse_hex_color("#zzzzzz"), [255, 255, 255, 255]);
    }

    #[test]
    fn sanitize_clamps_adversarial_values() {
        let mut cfg = Config::default();
        cfg.window.width = 0;
        cfg.window.refresh_ms = 0;
        cfg.window.scale = Some(f32::NAN);
        cfg.theme.card_radius = f32::INFINITY;
        cfg.theme.card_gap = f32::NEG_INFINITY;
        cfg.theme.bar_style = "unknown".into();
        cfg.theme.font_scale = f32::NAN;
        cfg.modules.order = (0..32).map(|i| format!("c{i}")).collect();
        cfg.modules.top_processes_count = 99_999;
        cfg.modules.gpu_select = (0..32).map(|i| format!("gpu:{i}")).collect();
        cfg.modules.disk_mounts = (0..100).map(|i| format!("/mnt/{i}")).collect();

        cfg.sanitize();

        assert_eq!(cfg.window.width, 220);
        assert_eq!(cfg.window.refresh_ms, 200);
        assert_eq!(cfg.window.scale, Some(1.0));
        assert_eq!(cfg.theme.card_radius, 14.0);
        assert_eq!(cfg.theme.card_gap, 10.0);
        assert_eq!(cfg.theme.bar_style, "bars");
        assert_eq!(cfg.theme.font_scale, 1.0);
        assert_eq!(cfg.modules.top_processes_count, 20);
        assert_eq!(cfg.modules.gpu_select.len(), 16);
        assert_eq!(cfg.modules.disk_mounts.len(), 16);
        assert_eq!(cfg.modules.order.len(), 16);

        cfg.theme.bar_style = "CLI".into();
        cfg.sanitize();
        assert_eq!(cfg.theme.bar_style, "cli");
    }

    #[test]
    fn save_is_atomic_with_strict_permissions() {
        let dir = std::env::temp_dir().join(format!("pulsehud_sec_test_{}", std::process::id()));
        let path = dir.join("config.toml");
        let cfg = Config::default();
        cfg.save(&path).expect("save should succeed");

        let meta = std::fs::metadata(&path).expect("saved file metadata");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);

        let loaded = Config::load_or_default(&path).expect("reload should succeed");
        assert_eq!(loaded.window.width, cfg.window.width);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
