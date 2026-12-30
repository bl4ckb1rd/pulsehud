use crate::render::theme::{rgba_to_color, with_alpha, Theme};
use tiny_skia::{
    Color, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder, Pixmap,
    Point, SpreadMode, Stroke, Transform,
};

pub fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    // Cubic bezier approximation constant for 90-degree arc
    let k = r * 0.5522848;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    if r > 0.0 {
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    }
    pb.line_to(x + w, y + h - r);
    if r > 0.0 {
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    }
    pb.line_to(x + r, y + h);
    if r > 0.0 {
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    }
    pb.line_to(x, y + r);
    if r > 0.0 {
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    }
    pb.close();
    pb.finish()
}

#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
    scale: f32,
) {
    let Some(path) = rounded_rect_path(x * scale, y * scale, w * scale, h * scale, r * scale)
    else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
    width: f32,
    scale: f32,
) {
    let inset = width * 0.5;
    let Some(path) = rounded_rect_path(
        (x + inset) * scale,
        (y + inset) * scale,
        (w - width) * scale,
        (h - width) * scale,
        (r - inset).max(0.0) * scale,
    ) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width * scale,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

pub fn draw_card(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, theme: &Theme, scale: f32) {
    // Base frosted translucent fill
    fill_rounded_rect(pixmap, x, y, w, h, theme.card_radius, theme.card_bg, scale);

    // Subtle top sheen gradient for glass depth
    if let Some(path) = rounded_rect_path(
        x * scale,
        y * scale,
        w * scale,
        h * scale,
        theme.card_radius * scale,
    ) {
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(x * scale, y * scale),
            Point::from_xy(x * scale, (y + h * 0.45) * scale),
            vec![
                GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, 14)),
                GradientStop::new(1.0, Color::from_rgba8(255, 255, 255, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            pixmap.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // Crisp 1px border
    stroke_rounded_rect(
        pixmap,
        x,
        y,
        w,
        h,
        theme.card_radius,
        theme.card_border,
        1.0,
        scale,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarStyle {
    Bars,
    Dots,
}

impl BarStyle {
    pub fn from_str_opt(s: &str) -> Self {
        if s.eq_ignore_ascii_case("dots") {
            Self::Dots
        } else {
            Self::Bars
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_progress_bar(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    ratio: f32,
    fill_rgba: [u8; 4],
    track: Color,
    style: BarStyle,
    scale: f32,
) {
    if style == BarStyle::Dots {
        draw_dotted_bar(pixmap, x, y, w, h, ratio, fill_rgba, track, scale);
        return;
    }
    let r = h * 0.5;
    fill_rounded_rect(pixmap, x, y, w, h, r, track, scale);
    let clamped = ratio.clamp(0.0, 1.0);
    let fill_w = (w * clamped).max(if clamped > 0.01 { h } else { 0.0 });
    if fill_w > 0.0 {
        fill_rounded_rect(pixmap, x, y, fill_w, h, r, rgba_to_color(fill_rgba), scale);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dotted_bar(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    ratio: f32,
    fill_rgba: [u8; 4],
    track: Color,
    scale: f32,
) {
    let r = (h * 0.5).clamp(2.2, 4.0);
    let diam = r * 2.0;
    let min_gap = 2.5_f32;
    let count = ((w + min_gap) / (diam + min_gap)).floor().max(1.0) as usize;
    let step = if count > 1 {
        (w - diam) / (count as f32 - 1.0)
    } else {
        0.0
    };
    let clamped = ratio.clamp(0.0, 1.0);
    let lit = if clamped <= 0.01 {
        0
    } else {
        (clamped * count as f32).round().clamp(1.0, count as f32) as usize
    };
    let fill = rgba_to_color(fill_rgba);
    let cy = y + h * 0.5;

    for i in 0..count {
        let cx = x + r + i as f32 * step;
        let color = if i < lit { fill } else { track };
        fill_circle(pixmap, cx, cy, r, color, scale);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_sparkline(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    values: &[f32],
    max_val: f32,
    accent: [u8; 4],
    fill_area: bool,
    scale: f32,
) {
    if values.len() < 2 {
        return;
    }

    // Subtle horizontal guide lines for chart framing
    if fill_area {
        let mut guide_paint = Paint::default();
        guide_paint.set_color(Color::from_rgba8(255, 255, 255, 14));
        let guide_stroke = Stroke {
            width: 1.0 * scale,
            ..Stroke::default()
        };
        for frac in [0.25_f32, 0.65_f32] {
            let gy = (y + h * frac) * scale;
            let mut gb = PathBuilder::new();
            gb.move_to(x * scale, gy);
            gb.line_to((x + w) * scale, gy);
            if let Some(gp) = gb.finish() {
                pixmap.stroke_path(
                    &gp,
                    &guide_paint,
                    &guide_stroke,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    let max_v = max_val.max(1e-3);
    let step = w / (values.len() - 1) as f32;

    let mut line_pb = PathBuilder::new();
    let mut area_pb = PathBuilder::new();

    for (i, &val) in values.iter().enumerate() {
        let px = (x + i as f32 * step) * scale;
        let norm = (val / max_v).clamp(0.0, 1.0);
        let py = (y + h - norm * (h - 2.0) - 1.0) * scale;
        if i == 0 {
            line_pb.move_to(px, py);
            area_pb.move_to(px, (y + h) * scale);
            area_pb.line_to(px, py);
        } else {
            line_pb.line_to(px, py);
            area_pb.line_to(px, py);
        }
    }

    if fill_area {
        area_pb.line_to((x + w) * scale, (y + h) * scale);
        area_pb.close();
        if let Some(area_path) = area_pb.finish() {
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(x * scale, y * scale),
                Point::from_xy(x * scale, (y + h) * scale),
                vec![
                    GradientStop::new(0.0, with_alpha(accent, 78)),
                    GradientStop::new(1.0, with_alpha(accent, 4)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                pixmap.fill_path(
                    &area_path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    if let Some(line_path) = line_pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(rgba_to_color(accent));
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.6 * scale,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pixmap.stroke_path(&line_path, &paint, &stroke, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_core_grid(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cores: &[f32],
    theme: &Theme,
    style: BarStyle,
    scale: f32,
) {
    if cores.is_empty() {
        return;
    }
    if style == BarStyle::Dots {
        draw_core_dots(pixmap, x, y, w, h, cores, theme, scale);
        return;
    }
    let gap = 3.0_f32;
    let n = cores.len() as f32;
    let bar_w = ((w - gap * (n - 1.0)) / n).max(3.0);

    for (i, &pct) in cores.iter().enumerate() {
        let bx = x + i as f32 * (bar_w + gap);
        fill_rounded_rect(pixmap, bx, y, bar_w, h, 2.0, theme.track_bg, scale);
        let fill_h = (h * (pct / 100.0).clamp(0.0, 1.0)).max(if pct > 2.0 { 2.0 } else { 0.0 });
        if fill_h > 0.0 {
            let col = theme.heat_rgba(pct, 70.0, 90.0, theme.accent_cpu);
            fill_rounded_rect(
                pixmap,
                bx,
                y + h - fill_h,
                bar_w,
                fill_h,
                2.0,
                rgba_to_color(col),
                scale,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_core_dots(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cores: &[f32],
    theme: &Theme,
    scale: f32,
) {
    let rows = 5_usize;
    let gap_x = 3.0_f32;
    let gap_y = 2.0_f32;
    let n = cores.len() as f32;
    let col_w = ((w - gap_x * (n - 1.0)) / n).max(3.0);
    let row_h = (h - gap_y * (rows as f32 - 1.0)) / rows as f32;
    let r = (col_w.min(row_h) * 0.5).clamp(1.2, 4.0);
    let step_y = (h - 2.0 * r) / (rows as f32 - 1.0);

    for (i, &pct) in cores.iter().enumerate() {
        let cx = x + i as f32 * (col_w + gap_x) + col_w * 0.5;
        let lit = if pct <= 2.0 {
            0
        } else {
            ((pct / 100.0) * rows as f32)
                .round()
                .clamp(1.0, rows as f32) as usize
        };

        for row_from_bottom in 0..rows {
            let cy = y + h - r - row_from_bottom as f32 * step_y;
            let color = if row_from_bottom < lit {
                let row_pct = ((row_from_bottom + 1) as f32 / rows as f32) * 100.0;
                rgba_to_color(theme.heat_rgba(row_pct, 70.0, 90.0, theme.accent_cpu))
            } else {
                theme.track_bg
            };
            fill_circle(pixmap, cx, cy, r, color, scale);
        }
    }
}

fn fill_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Color, scale: f32) {
    if let Some(path) = PathBuilder::from_circle(cx * scale, cy * scale, r * scale) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

pub fn draw_dot(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, color: [u8; 4], scale: f32) {
    fill_circle(pixmap, cx, cy, r, rgba_to_color(color), scale);
}
