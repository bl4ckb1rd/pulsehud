use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Icon, MenuItem, Tray};
use pulsehud::config::Config;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Debug)]
pub enum TrayCommand {
    ApplyConfig(Box<Config>),
    Quit,
}

pub struct TrayController {
    handle: Handle<PulseTray>,
    shared_cfg: Arc<Mutex<Config>>,
    shared_outputs: Arc<Mutex<Vec<String>>>,
    shared_gpus: Arc<Mutex<Vec<(String, String)>>>,
}

impl TrayController {
    pub fn spawn(cfg: Config, cfg_path: PathBuf, tx: Sender<TrayCommand>) -> Option<Self> {
        let shared_cfg = Arc::new(Mutex::new(cfg));
        let shared_outputs = Arc::new(Mutex::new(Vec::new()));
        let shared_gpus = Arc::new(Mutex::new(Vec::new()));

        let tray = PulseTray {
            cfg: shared_cfg.clone(),
            outputs: shared_outputs.clone(),
            gpus: shared_gpus.clone(),
            cfg_path,
            tx,
            icon_pixmap: render_tray_icon(),
        };

        match tray.spawn() {
            Ok(handle) => {
                eprintln!("[pulsehud] system tray active (StatusNotifierItem)");
                Some(Self {
                    handle,
                    shared_cfg,
                    shared_outputs,
                    shared_gpus,
                })
            }
            Err(e) => {
                eprintln!("[pulsehud] system tray unavailable ({e}); continuing without tray icon");
                None
            }
        }
    }

    pub fn sync_config(&self, cfg: &Config) {
        if let Ok(mut guard) = self.shared_cfg.lock() {
            *guard = cfg.clone();
        }
        self.handle.update(|_| {});
    }

    pub fn sync_outputs(&self, outputs: Vec<String>) {
        if let Ok(mut guard) = self.shared_outputs.lock() {
            if *guard == outputs {
                return;
            }
            *guard = outputs;
        }
        self.handle.update(|_| {});
    }

    pub fn sync_gpus(&self, gpus: Vec<(String, String)>) {
        if let Ok(mut guard) = self.shared_gpus.lock() {
            if *guard == gpus {
                return;
            }
            *guard = gpus;
        }
        self.handle.update(|_| {});
    }
}

struct PulseTray {
    cfg: Arc<Mutex<Config>>,
    outputs: Arc<Mutex<Vec<String>>>,
    gpus: Arc<Mutex<Vec<(String, String)>>>,
    cfg_path: PathBuf,
    tx: Sender<TrayCommand>,
    icon_pixmap: Vec<Icon>,
}

impl PulseTray {
    fn mutate(&self, f: impl FnOnce(&mut Config)) {
        let updated = {
            let Ok(mut guard) = self.cfg.lock() else {
                return;
            };
            f(&mut guard);
            guard.clone()
        };
        if let Err(e) = updated.save(&self.cfg_path) {
            eprintln!("[pulsehud] failed to save config: {e:#}");
        }
        let _ = self.tx.send(TrayCommand::ApplyConfig(Box::new(updated)));
    }
}

impl Tray for PulseTray {
    fn id(&self) -> String {
        "pulsehud".into()
    }

    fn title(&self) -> String {
        "PulseHUD".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon_pixmap.clone()
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let cfg = self.cfg.lock().map(|g| g.clone()).unwrap_or_default();
        let known_outputs = self.outputs.lock().map(|g| g.clone()).unwrap_or_default();
        let known_gpus = self.gpus.lock().map(|g| g.clone()).unwrap_or_default();

        // Anchor radio selection
        let anchors = ["top-right", "top-left", "bottom-right", "bottom-left"];
        let anchor_labels = ["Top-Right", "Top-Left", "Bottom-Right", "Bottom-Left"];
        let cur_anchor = anchors
            .iter()
            .position(|a| a.eq_ignore_ascii_case(&cfg.window.anchor))
            .unwrap_or(0);

        // Displays radio selection
        let mut display_values: Vec<String> = vec!["all".into(), "focused".into()];
        let mut display_labels: Vec<String> = vec!["All Displays".into(), "Focused Display".into()];
        for name in &known_outputs {
            display_values.push(name.clone());
            display_labels.push(format!("Only {name}"));
        }
        let cur_display = display_values
            .iter()
            .position(|v| v.eq_ignore_ascii_case(&cfg.window.outputs))
            .unwrap_or(0);
        let display_values_cb = display_values.clone();

        // Opacity radio selection
        let opacities: [(u8, &str); 4] = [
            (0xe6, "High (90%)"),
            (0xc4, "Medium (77%)"),
            (0x8c, "Low (55%)"),
            (0x59, "Ultra Light (35%)"),
        ];
        let cur_alpha = cfg.theme.card_opacity();
        let cur_opacity_idx = opacities
            .iter()
            .enumerate()
            .min_by_key(|(_, (a, _))| (*a as i32 - cur_alpha as i32).abs())
            .map(|(i, _)| i)
            .unwrap_or(1);

        // Theme preset radio selection
        let theme_keys = [
            "obsidian",
            "nord",
            "catppuccin",
            "minimal",
            "tokyo_night",
            "gruvbox",
            "rose_pine",
            "dracula",
        ];
        let theme_labels = [
            "Obsidian Glass",
            "Nord Frost",
            "Catppuccin Mocha",
            "Minimal Clear",
            "Tokyo Night",
            "Gruvbox Dark",
            "Rosé Pine",
            "Dracula",
        ];
        let cur_theme_idx = cfg.theme.detected_preset_index().unwrap_or(usize::MAX);

        // Layout radio selection
        let layouts = ["vertical", "horizontal"];
        let layout_labels = ["Vertical Stack", "Horizontal Bar"];
        let cur_layout_idx = usize::from(cfg.window.layout.eq_ignore_ascii_case("horizontal"));

        // Bar style radio selection
        let bar_styles = ["bars", "cli"];
        let bar_style_labels = ["Bars (Default)", "CLI (Terminal Blocks)"];
        let cur_bar_style_idx = usize::from(cfg.theme.bar_style.eq_ignore_ascii_case("cli"));

        // Refresh rate radio selection
        let rates: [(u64, &str); 4] = [
            (500, "500 ms"),
            (1000, "1 second"),
            (2000, "2 seconds"),
            (5000, "5 seconds"),
        ];
        let cur_rate_idx = rates
            .iter()
            .position(|(ms, _)| *ms == cfg.window.refresh_ms)
            .unwrap_or(1);

        let mut modules_items: Vec<MenuItem<Self>> = vec![
            CheckmarkItem {
                label: "Clock & Host Header".into(),
                checked: cfg.modules.header,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.header = !c.modules.header);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "CPU & Per-Core Grid".into(),
                checked: cfg.modules.cpu,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.cpu = !c.modules.cpu);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "GPU & VRAM".into(),
                checked: cfg.modules.gpu,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.gpu = !c.modules.gpu);
                }),
                ..Default::default()
            }
            .into(),
        ];

        if known_gpus.len() > 1 {
            let mut gpu_items: Vec<MenuItem<Self>> = vec![CheckmarkItem {
                label: "Auto (Primary)".into(),
                checked: cfg.modules.gpu_select.is_empty(),
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.gpu_select.clear());
                }),
                ..Default::default()
            }
            .into()];
            for (gpu_id, gpu_name) in &known_gpus {
                let id_cb = gpu_id.clone();
                let is_selected = cfg
                    .modules
                    .gpu_select
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("all") || s.eq_ignore_ascii_case(gpu_id));
                gpu_items.push(
                    CheckmarkItem {
                        label: format!("{gpu_name} ({gpu_id})"),
                        checked: is_selected,
                        activate: Box::new(move |this: &mut Self| {
                            let id = id_cb.clone();
                            this.mutate(|c| {
                                if let Some(pos) = c
                                    .modules
                                    .gpu_select
                                    .iter()
                                    .position(|s| s.eq_ignore_ascii_case(&id))
                                {
                                    c.modules.gpu_select.remove(pos);
                                } else {
                                    c.modules
                                        .gpu_select
                                        .retain(|s| !s.eq_ignore_ascii_case("all"));
                                    c.modules.gpu_select.push(id);
                                }
                            });
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            modules_items.push(
                SubMenu {
                    label: "Select GPUs".into(),
                    submenu: gpu_items,
                    ..Default::default()
                }
                .into(),
            );
        }

        modules_items.extend([
            CheckmarkItem {
                label: "Memory & Swap".into(),
                checked: cfg.modules.memory,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.memory = !c.modules.memory);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Disks".into(),
                checked: cfg.modules.disks,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.disks = !c.modules.disks);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Thermals, Fans & Power".into(),
                checked: cfg.modules.thermals_fans,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.thermals_fans = !c.modules.thermals_fans);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Network".into(),
                checked: cfg.modules.network,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.network = !c.modules.network);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Now Playing (MPRIS2)".into(),
                checked: cfg.modules.media,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.media = !c.modules.media);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Top Processes".into(),
                checked: cfg.modules.top_processes,
                activate: Box::new(|this: &mut Self| {
                    this.mutate(|c| c.modules.top_processes = !c.modules.top_processes);
                }),
                ..Default::default()
            }
            .into(),
        ]);

        vec![
            SubMenu {
                label: "Modules".into(),
                submenu: modules_items,
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Position".into(),
                submenu: vec![RadioGroup {
                    selected: cur_anchor,
                    select: Box::new(move |this: &mut Self, idx| {
                        if let Some(&val) = anchors.get(idx) {
                            this.mutate(|c| c.window.anchor = val.into());
                        }
                    }),
                    options: anchor_labels
                        .iter()
                        .map(|l| RadioItem {
                            label: (*l).into(),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into()],
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Displays".into(),
                submenu: vec![RadioGroup {
                    selected: cur_display,
                    select: Box::new(move |this: &mut Self, idx| {
                        if let Some(val) = display_values_cb.get(idx) {
                            let v = val.clone();
                            this.mutate(|c| c.window.outputs = v);
                        }
                    }),
                    options: display_labels
                        .into_iter()
                        .map(|l| RadioItem {
                            label: l,
                            ..Default::default()
                        })
                        .collect(),
                }
                .into()],
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Appearance".into(),
                submenu: vec![
                    CheckmarkItem {
                        label: "Frosted Blur (KWin)".into(),
                        checked: cfg.window.blur,
                        activate: Box::new(|this: &mut Self| {
                            this.mutate(|c| c.window.blur = !c.window.blur);
                        }),
                        ..Default::default()
                    }
                    .into(),
                    CheckmarkItem {
                        label: "Click-through".into(),
                        checked: cfg.window.click_through,
                        activate: Box::new(|this: &mut Self| {
                            this.mutate(|c| c.window.click_through = !c.window.click_through);
                        }),
                        ..Default::default()
                    }
                    .into(),
                    MenuItem::Separator,
                    SubMenu {
                        label: "Theme Preset".into(),
                        submenu: vec![RadioGroup {
                            selected: cur_theme_idx,
                            select: Box::new(move |this: &mut Self, idx| {
                                if let Some(&key) = theme_keys.get(idx) {
                                    this.mutate(|c| {
                                        c.theme = c.theme.preset_preserving_style(key);
                                    });
                                }
                            }),
                            options: theme_labels
                                .iter()
                                .map(|l| RadioItem {
                                    label: (*l).into(),
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into()],
                        ..Default::default()
                    }
                    .into(),
                    SubMenu {
                        label: "Layout".into(),
                        submenu: vec![RadioGroup {
                            selected: cur_layout_idx,
                            select: Box::new(move |this: &mut Self, idx| {
                                if let Some(&val) = layouts.get(idx) {
                                    this.mutate(|c| c.window.layout = val.into());
                                }
                            }),
                            options: layout_labels
                                .iter()
                                .map(|l| RadioItem {
                                    label: (*l).into(),
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into()],
                        ..Default::default()
                    }
                    .into(),
                    SubMenu {
                        label: "Bar Style".into(),
                        submenu: vec![RadioGroup {
                            selected: cur_bar_style_idx,
                            select: Box::new(move |this: &mut Self, idx| {
                                if let Some(&style) = bar_styles.get(idx) {
                                    this.mutate(|c| c.theme.bar_style = style.into());
                                }
                            }),
                            options: bar_style_labels
                                .iter()
                                .map(|l| RadioItem {
                                    label: (*l).into(),
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into()],
                        ..Default::default()
                    }
                    .into(),
                    SubMenu {
                        label: "Card Opacity".into(),
                        submenu: vec![RadioGroup {
                            selected: cur_opacity_idx,
                            select: Box::new(move |this: &mut Self, idx| {
                                if let Some(&(alpha, _)) = opacities.get(idx) {
                                    this.mutate(|c| c.theme.set_card_opacity(alpha));
                                }
                            }),
                            options: opacities
                                .iter()
                                .map(|(_, l)| RadioItem {
                                    label: (*l).into(),
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into()],
                        ..Default::default()
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
            SubMenu {
                label: "Refresh Rate".into(),
                submenu: vec![RadioGroup {
                    selected: cur_rate_idx,
                    select: Box::new(move |this: &mut Self, idx| {
                        if let Some(&(ms, _)) = rates.get(idx) {
                            this.mutate(|c| c.window.refresh_ms = ms);
                        }
                    }),
                    options: rates
                        .iter()
                        .map(|(_, l)| RadioItem {
                            label: (*l).into(),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into()],
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open config.toml".into(),
                activate: Box::new(|this: &mut Self| {
                    if !this.cfg_path.exists() {
                        if let Ok(guard) = this.cfg.lock() {
                            let _ = guard.save(&this.cfg_path);
                        }
                    }
                    match std::fs::canonicalize(&this.cfg_path) {
                        Ok(canon) => {
                            if let Err(e) = Command::new("xdg-open")
                                .arg(&canon)
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn()
                            {
                                eprintln!("[pulsehud] failed to launch xdg-open: {e}");
                            }
                        }
                        Err(e) => eprintln!("[pulsehud] failed to resolve config path: {e}"),
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit PulseHUD".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Renders a crisp 32x32 PulseHUD waveform icon in SNI ARGB32 network byte order.
fn render_tray_icon() -> Vec<Icon> {
    let size = 32u32;
    let Some(mut pm) = Pixmap::new(size, size) else {
        return Vec::new();
    };

    // Rounded dark badge background
    if let Some(bg_path) = pulsehud::render::canvas::rounded_rect_path(2.0, 2.0, 28.0, 28.0, 7.0) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(15, 20, 28, 235));
        p.anti_alias = true;
        pm.fill_path(
            &bg_path,
            &p,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut border = Paint::default();
        border.set_color(Color::from_rgba8(56, 189, 248, 160));
        border.anti_alias = true;
        let stroke = Stroke {
            width: 1.5,
            ..Stroke::default()
        };
        pm.stroke_path(&bg_path, &border, &stroke, Transform::identity(), None);
    }

    // Cyan pulse waveform
    let mut pb = PathBuilder::new();
    pb.move_to(5.5, 17.5);
    pb.line_to(10.0, 17.5);
    pb.line_to(12.8, 9.0);
    pb.line_to(16.4, 23.0);
    pb.line_to(19.6, 13.5);
    pb.line_to(22.0, 17.5);
    pb.line_to(26.5, 17.5);
    if let Some(wave) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(56, 189, 248, 255));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 2.3,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&wave, &paint, &stroke, Transform::identity(), None);
    }

    // Convert premultiplied RGBA -> ARGB32 big-endian for StatusNotifierItem
    let mut argb = Vec::with_capacity((size * size * 4) as usize);
    let (pixels, _) = pm.data().as_chunks::<4>();
    for px in pixels {
        argb.push(px[3]); // A
        argb.push(px[0]); // R
        argb.push(px[1]); // G
        argb.push(px[2]); // B
    }

    vec![Icon {
        width: size as i32,
        height: size as i32,
        data: argb,
    }]
}
