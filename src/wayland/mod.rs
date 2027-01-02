use crate::tray::{TrayCommand, TrayController};
use anyhow::{Context, Result};
use pulsehud::config::{Config, ConfigWatcher};
use pulsehud::metrics::{mpris_play_pause, MetricsCollector};
use pulsehud::render::{blit_rgba_to_argb8888, CardRect, HudRenderer, RenderedFrame};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static TOGGLE_VISIBILITY: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

extern "C" fn handle_toggle_signal(_sig: libc::c_int) {
    TOGGLE_VISIBILITY.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() {
    // SAFETY: Both signal handlers only perform an async-signal-safe atomic store.
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_shutdown_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_shutdown_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGUSR1,
            handle_toggle_signal as *const () as libc::sighandler_t,
        );
    }
}
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols_plasma::blur::client::{
    org_kde_kwin_blur::OrgKdeKwinBlur, org_kde_kwin_blur_manager::OrgKdeKwinBlurManager,
};

struct MonitorSurface {
    output: Option<wl_output::WlOutput>,
    output_name: Option<String>,
    layer: LayerSurface,
    pool: SlotPool,
    blur: Option<OrgKdeKwinBlur>,
    configured: bool,
    scale_factor: i32,
    last_logical_size: (u32, u32),
    last_cards: Vec<CardRect>,
}

struct HudApp {
    registry_state: RegistryState,
    output_state: OutputState,
    compositor_state: CompositorState,
    seat_state: SeatState,
    pointer: Option<wl_pointer::WlPointer>,
    layer_shell: LayerShell,
    shm: Shm,
    blur_manager: Option<OrgKdeKwinBlurManager>,

    surfaces: Vec<MonitorSurface>,
    cfg: Config,
    last_ipv4: Option<String>,
    visible: bool,
    exit: bool,
    needs_redraw: bool,
}

impl HudApp {
    fn sync_outputs(&mut self, qh: &QueueHandle<Self>) {
        let mode = self.cfg.window.outputs.trim().to_ascii_lowercase();

        if mode == "focused" {
            // Keep a single surface with output = None
            let already_focused = self.surfaces.len() == 1 && self.surfaces[0].output.is_none();
            if !already_focused {
                self.clear_surfaces();
                if let Ok(ms) = self.create_monitor_surface(qh, None, None, 1) {
                    self.surfaces.push(ms);
                }
            }
            return;
        }

        // Collect all currently known Wayland outputs
        let mut desired: Vec<(wl_output::WlOutput, Option<String>, i32)> = Vec::new();
        let filter_names: Option<Vec<String>> = if mode == "all" || mode.is_empty() {
            None
        } else {
            Some(
                self.cfg
                    .window
                    .outputs
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect(),
            )
        };

        for output in self.output_state.outputs() {
            let info = self.output_state.info(&output);
            let name = info.as_ref().and_then(|i| i.name.clone());
            let scale = info.as_ref().map(|i| i.scale_factor.max(1)).unwrap_or(1);

            let include = match (&filter_names, &name) {
                (None, _) => true,
                (Some(list), Some(n)) => list.iter().any(|f| f == &n.to_ascii_lowercase()),
                (Some(_), None) => false,
            };

            if include {
                desired.push((output, name, scale));
            }
        }

        // Remove surfaces whose output is no longer desired
        let mut i = 0;
        while i < self.surfaces.len() {
            let keep = match &self.surfaces[i].output {
                Some(out) => desired.iter().any(|(d, _, _)| d.id() == out.id()),
                None => false,
            };
            if !keep {
                let mut removed = self.surfaces.remove(i);
                if let Some(blur) = removed.blur.take() {
                    blur.release();
                }
            } else {
                i += 1;
            }
        }

        // Add surfaces for newly connected outputs
        for (output, name, scale) in desired {
            let exists = self
                .surfaces
                .iter()
                .any(|s| s.output.as_ref().map(|o| o.id()) == Some(output.id()));
            if !exists {
                if let Ok(ms) = self.create_monitor_surface(qh, Some(output), name, scale) {
                    self.surfaces.push(ms);
                }
            }
        }
    }

    fn clear_surfaces(&mut self) {
        for mut s in self.surfaces.drain(..) {
            if let Some(blur) = s.blur.take() {
                blur.release();
            }
        }
    }

    fn create_monitor_surface(
        &self,
        qh: &QueueHandle<Self>,
        output: Option<wl_output::WlOutput>,
        output_name: Option<String>,
        scale_factor: i32,
    ) -> Result<MonitorSurface> {
        let wl_surf = self.compositor_state.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            wl_surf,
            parse_layer(&self.cfg.window.layer),
            Some("pulsehud"),
            output.as_ref(),
        );

        let init_w = self.cfg.window.width;
        let init_h = 640;
        let pool = SlotPool::new((init_w * init_h * 4 * 2) as usize, &self.shm)
            .context("failed to create Wayland SHM pool")?;

        let mut ms = MonitorSurface {
            output,
            output_name,
            layer,
            pool,
            blur: None,
            configured: false,
            scale_factor: scale_factor.max(1),
            last_logical_size: (init_w, init_h),
            last_cards: Vec::new(),
        };
        apply_layer_config(&self.compositor_state, &self.cfg, &mut ms, init_w, init_h);
        ms.layer.commit();
        Ok(ms)
    }

    fn apply_config_to_all(&mut self) {
        for ms in &mut self.surfaces {
            let size = ms.last_logical_size;
            apply_layer_config(&self.compositor_state, &self.cfg, ms, size.0, size.1);
            ms.last_cards.clear();
        }
    }

    fn draw_all(
        &mut self,
        qh: &QueueHandle<Self>,
        renderer: &mut HudRenderer,
        collector: &mut MetricsCollector,
    ) -> Result<()> {
        if !self.surfaces.iter().any(|s| s.configured) {
            return Ok(());
        }

        let snap = collector.sample(&self.cfg.modules);
        self.last_ipv4 = snap.network.as_ref().and_then(|n| n.ipv4.clone());
        let mut frame_cache: HashMap<u32, RenderedFrame> = HashMap::new();

        for ms in &mut self.surfaces {
            if !ms.configured {
                continue;
            }
            let scale = self
                .cfg
                .window
                .scale
                .unwrap_or(ms.scale_factor.max(1) as f32);
            let scale_key = (scale * 100.0).round() as u32;

            let frame = frame_cache
                .entry(scale_key)
                .or_insert_with(|| renderer.render(&self.cfg, &snap, scale));

            let logical_size = (frame.logical_width, frame.logical_height);
            if logical_size != ms.last_logical_size {
                ms.layer.set_size(logical_size.0, logical_size.1);
                ms.last_logical_size = logical_size;
            }

            let phys_w = frame.pixmap.width();
            let phys_h = frame.pixmap.height();
            let stride = (phys_w * 4) as i32;

            let (buffer, canvas) = ms
                .pool
                .create_buffer(
                    phys_w as i32,
                    phys_h as i32,
                    stride,
                    wl_shm::Format::Argb8888,
                )
                .context("failed to allocate Wayland SHM buffer")?;

            blit_rgba_to_argb8888(frame.pixmap.data(), canvas);

            {
                let surface = ms.layer.wl_surface();
                let buf_scale = scale.round().max(1.0) as i32;
                surface.set_buffer_scale(buf_scale);
                surface.damage_buffer(0, 0, phys_w as i32, phys_h as i32);
                buffer
                    .attach_to(surface)
                    .context("failed to attach Wayland SHM buffer")?;
            }

            update_surface_blur(
                &self.compositor_state,
                &self.blur_manager,
                self.cfg.window.blur,
                qh,
                ms,
                &frame.cards,
            );
            ms.layer.wl_surface().commit();
        }

        self.needs_redraw = false;
        Ok(())
    }
}

fn apply_layer_config(
    compositor_state: &CompositorState,
    cfg: &Config,
    ms: &mut MonitorSurface,
    width: u32,
    height: u32,
) {
    ms.layer.set_anchor(parse_anchor(&cfg.window.anchor));
    ms.layer.set_margin(
        cfg.window.margin_top,
        cfg.window.margin_right,
        cfg.window.margin_bottom,
        cfg.window.margin_left,
    );
    ms.layer.set_exclusive_zone(0);
    ms.layer
        .set_keyboard_interactivity(KeyboardInteractivity::None);
    ms.layer.set_size(width, height);

    if cfg.window.click_through {
        if let Ok(empty_region) = Region::new(compositor_state) {
            ms.layer
                .wl_surface()
                .set_input_region(Some(empty_region.wl_region()));
        }
    } else {
        ms.layer.wl_surface().set_input_region(None);
    }
}

fn update_surface_blur(
    compositor_state: &CompositorState,
    blur_manager: &Option<OrgKdeKwinBlurManager>,
    enabled: bool,
    qh: &QueueHandle<HudApp>,
    ms: &mut MonitorSurface,
    cards: &[CardRect],
) {
    if !enabled {
        if let Some(blur) = ms.blur.take() {
            blur.release();
        }
        if let Some(mgr) = blur_manager {
            mgr.unset(ms.layer.wl_surface());
        }
        ms.last_cards.clear();
        return;
    }

    if ms.last_cards == cards && ms.blur.is_some() {
        return;
    }

    let Some(mgr) = blur_manager else {
        return;
    };

    let blur = ms
        .blur
        .get_or_insert_with(|| mgr.create(ms.layer.wl_surface(), qh, ()));

    if let Ok(region) = Region::new(compositor_state) {
        for c in cards {
            region.add(c.x + 2, c.y + 2, (c.w - 4).max(1), (c.h - 4).max(1));
        }
        blur.set_region(Some(region.wl_region()));
        blur.commit();
    }
    ms.last_cards = cards.to_vec();
}

pub fn run(
    cfg: Config,
    watcher: ConfigWatcher,
    tray: Option<TrayController>,
    tray_rx: Receiver<TrayCommand>,
) -> Result<()> {
    SHUTDOWN_REQUESTED.store(false, Ordering::Relaxed);
    install_signal_handlers();

    let conn = Connection::connect_to_env()
        .context("failed to connect to Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut event_queue) =
        registry_queue_init(&conn).context("failed to initialize Wayland registry")?;
    let qh = event_queue.handle();

    let compositor_state =
        CompositorState::bind(&globals, &qh).context("wl_compositor not available")?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .context("zwlr_layer_shell_v1 not available on this compositor")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm not available")?;
    let blur_manager = globals
        .bind::<OrgKdeKwinBlurManager, _, _>(&qh, 1..=1, ())
        .ok();

    if blur_manager.is_some() {
        eprintln!("[pulsehud] KDE KWin blur protocol active");
    }

    let mut app = HudApp {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        compositor_state,
        seat_state: SeatState::new(&globals, &qh),
        pointer: None,
        layer_shell,
        shm,
        blur_manager,
        surfaces: Vec::new(),
        cfg,
        last_ipv4: None,
        visible: true,
        exit: false,
        needs_redraw: false,
    };

    // Roundtrip to receive initial wl_output info (names, scales)
    event_queue.roundtrip(&mut app)?;
    app.sync_outputs(&qh);
    if !app.surfaces.is_empty() {
        let names: Vec<String> = app
            .surfaces
            .iter()
            .map(|s| s.output_name.clone().unwrap_or_else(|| "focused".into()))
            .collect();
        eprintln!(
            "[pulsehud] attached to {} display(s): {}",
            app.surfaces.len(),
            names.join(", ")
        );
    }
    let _ = conn.flush();

    let mut collector = MetricsCollector::new();
    if let Some(ref t) = tray {
        t.sync_gpus(collector.available_gpus());
    }
    let mut renderer = HudRenderer::new();

    // Wait for at least one surface configure
    let start_wait = Instant::now();
    while !app.surfaces.iter().any(|s| s.configured)
        && !app.exit
        && start_wait.elapsed() < Duration::from_secs(3)
    {
        event_queue.blocking_dispatch(&mut app)?;
    }

    if app.exit {
        return Ok(());
    }

    app.draw_all(&qh, &mut renderer, &mut collector)?;
    let _ = conn.flush();

    let mut next_tick = Instant::now() + Duration::from_millis(app.cfg.window.refresh_ms.max(200));

    while !app.exit && !SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
        if TOGGLE_VISIBILITY.swap(false, Ordering::Relaxed) {
            app.visible = !app.visible;
            if app.visible {
                app.sync_outputs(&qh);
                app.needs_redraw = true;
                next_tick = Instant::now();
                eprintln!("[pulsehud] visibility: shown");
            } else {
                app.clear_surfaces();
                let _ = conn.flush();
                eprintln!("[pulsehud] visibility: hidden");
            }
        }
        event_queue.dispatch_pending(&mut app)?;
        let _ = conn.flush();

        // Check for live tray menu commands
        while let Ok(cmd) = tray_rx.try_recv() {
            match cmd {
                TrayCommand::ApplyConfig(new_cfg) => {
                    let new_cfg = *new_cfg;
                    let outputs_changed = new_cfg.window.outputs != app.cfg.window.outputs
                        || new_cfg.window.layer != app.cfg.window.layer;
                    app.cfg = new_cfg;
                    if outputs_changed {
                        app.clear_surfaces();
                        app.sync_outputs(&qh);
                    } else {
                        app.apply_config_to_all();
                    }
                    app.needs_redraw = true;
                    next_tick =
                        Instant::now() + Duration::from_millis(app.cfg.window.refresh_ms.max(200));
                }
                TrayCommand::Quit => {
                    app.exit = true;
                }
            }
        }
        if app.exit {
            break;
        }

        // Sync known display names into tray menu
        if let Some(ref t) = tray {
            let mut out_names: Vec<String> = app
                .output_state
                .outputs()
                .filter_map(|o| app.output_state.info(&o).and_then(|i| i.name))
                .collect();
            out_names.sort();
            t.sync_outputs(out_names);
        }

        // Check for hot-reloaded config from disk
        if let Some(new_cfg) = watcher.take_reloaded() {
            eprintln!("[pulsehud] reloaded config");
            let outputs_changed = new_cfg.window.outputs != app.cfg.window.outputs
                || new_cfg.window.layer != app.cfg.window.layer;
            app.cfg = new_cfg;
            if let Some(ref t) = tray {
                t.sync_config(&app.cfg);
            }
            if outputs_changed {
                app.clear_surfaces();
                app.sync_outputs(&qh);
            } else {
                app.apply_config_to_all();
            }
            app.draw_all(&qh, &mut renderer, &mut collector)?;
            let _ = conn.flush();
            next_tick = Instant::now() + Duration::from_millis(app.cfg.window.refresh_ms.max(200));
        }

        let now = Instant::now();
        if now >= next_tick || app.needs_redraw {
            app.draw_all(&qh, &mut renderer, &mut collector)?;
            let _ = conn.flush();
            if now >= next_tick {
                next_tick =
                    Instant::now() + Duration::from_millis(app.cfg.window.refresh_ms.max(200));
            }
            continue;
        }

        let timeout_ms = (next_tick - now).as_millis().min(120) as i32;
        if let Some(guard) = conn.prepare_read() {
            let fd = guard.connection_fd().as_raw_fd();
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to a single valid `libc::pollfd` for the live Wayland fd.
            let ret = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if ret > 0 && (pfd.revents & libc::POLLIN) != 0 {
                let _ = guard.read();
            } else {
                drop(guard);
            }
        }
    }

    // Release KWin blur & Wayland surfaces cleanly on exit
    app.clear_surfaces();
    let _ = conn.flush();
    Ok(())
}

fn parse_anchor(s: &str) -> Anchor {
    match s.to_ascii_lowercase().as_str() {
        "top-left" => Anchor::TOP | Anchor::LEFT,
        "bottom-right" => Anchor::BOTTOM | Anchor::RIGHT,
        "bottom-left" => Anchor::BOTTOM | Anchor::LEFT,
        _ => Anchor::TOP | Anchor::RIGHT,
    }
}

fn parse_layer(s: &str) -> Layer {
    match s.to_ascii_lowercase().as_str() {
        "background" => Layer::Background,
        "top" => Layer::Top,
        "overlay" => Layer::Overlay,
        _ => Layer::Bottom,
    }
}

impl CompositorHandler for HudApp {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        for ms in &mut self.surfaces {
            if ms.layer.wl_surface().id() == surface.id() {
                ms.scale_factor = new_factor.max(1);
                self.needs_redraw = true;
            }
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for HudApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.sync_outputs(qh);
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(info) = self.output_state.info(&output) {
            for ms in &mut self.surfaces {
                if ms.output.as_ref().map(|o| o.id()) == Some(output.id()) {
                    ms.scale_factor = info.scale_factor.max(1);
                    ms.output_name = info.name.clone();
                }
            }
        }
        self.sync_outputs(qh);
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.sync_outputs(qh);
    }
}

impl LayerShellHandler for HudApp {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        self.surfaces
            .retain(|s| s.layer.wl_surface().id() != layer.wl_surface().id());
        if self.surfaces.is_empty() {
            self.exit = true;
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        _configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        for ms in &mut self.surfaces {
            if ms.layer.wl_surface().id() == layer.wl_surface().id() {
                ms.configured = true;
                self.needs_redraw = true;
            }
        }
    }
}

impl ShmHandler for HudApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for HudApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

impl SeatHandler for HudApp {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {
    }
}

impl PointerHandler for HudApp {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        if self.cfg.window.click_through {
            return;
        }
        const BTN_LEFT: u32 = 0x110;
        for ev in events {
            if let PointerEventKind::Release { button, .. } = ev.kind {
                if button != BTN_LEFT {
                    continue;
                }
                let (px, py) = (ev.position.0 as i32, ev.position.1 as i32);
                let hit = self
                    .surfaces
                    .iter()
                    .find(|ms| ms.layer.wl_surface().id() == ev.surface.id())
                    .and_then(|ms| {
                        ms.last_cards
                            .iter()
                            .find(|c| px >= c.x && px < c.x + c.w && py >= c.y && py < c.y + c.h)
                            .map(|c| c.kind)
                    });
                if let Some(kind) = hit {
                    self.handle_card_click(kind);
                }
            }
        }
    }
}

impl HudApp {
    fn handle_card_click(&self, kind: &str) {
        match kind {
            "media" => {
                mpris_play_pause();
            }
            "cpu" | "top_processes" => {
                if let Some(ref cmd) = self.cfg.actions.cpu_cmd {
                    spawn_command(cmd);
                }
            }
            "gpu" => {
                if let Some(ref cmd) = self.cfg.actions.gpu_cmd {
                    spawn_command(cmd);
                }
            }
            "network" if self.cfg.actions.net_copy_ip => {
                if let Some(ref ip) = self.last_ipv4 {
                    let _ = std::process::Command::new("wl-copy").arg(ip).spawn();
                }
            }
            _ => {}
        }
    }
}

fn spawn_command(cmdline: &str) {
    let mut parts = cmdline.split_whitespace();
    let Some(prog) = parts.next() else {
        return;
    };
    let args: Vec<&str> = parts.collect();
    let _ = std::process::Command::new(prog).args(args).spawn();
}

impl Dispatch<OrgKdeKwinBlurManager, ()> for HudApp {
    fn event(
        _state: &mut Self,
        _proxy: &OrgKdeKwinBlurManager,
        _event: <OrgKdeKwinBlurManager as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdeKwinBlur, ()> for HudApp {
    fn event(
        _state: &mut Self,
        _proxy: &OrgKdeKwinBlur,
        _event: <OrgKdeKwinBlur as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

delegate_compositor!(HudApp);
delegate_output!(HudApp);
delegate_shm!(HudApp);
delegate_seat!(HudApp);
delegate_pointer!(HudApp);
delegate_layer!(HudApp);
delegate_registry!(HudApp);
