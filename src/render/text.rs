use cosmic_text::{
    Align, Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, SwashCache,
    Weight,
};
use std::collections::HashMap;
use tiny_skia::Pixmap;

pub struct TextRenderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    family_cache: HashMap<String, bool>,
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRenderer {
    pub fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
            family_cache: HashMap::new(),
        }
    }

    fn has_family(&mut self, name: &str) -> bool {
        if let Some(&found) = self.family_cache.get(name) {
            return found;
        }
        let found = self.font_system.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(fam, _)| fam.eq_ignore_ascii_case(name))
        });
        if self.family_cache.len() >= 64 {
            self.family_cache.clear();
        }
        self.family_cache.insert(name.to_string(), found);
        found
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        max_w: f32,
        text: &str,
        font_size: f32,
        color: [u8; 4],
        family_name: &str,
        bold: bool,
        align_right: bool,
        scale: f32,
    ) {
        let px_size = font_size * scale;
        let line_height = px_size * 1.25;
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(px_size, line_height));
        buffer.set_size(Some(max_w * scale), Some(line_height * 2.0));

        let family = if family_name.is_empty() {
            Family::SansSerif
        } else if self.has_family(family_name) {
            Family::Name(family_name)
        } else if family_name.to_ascii_lowercase().contains("mono")
            || family_name.to_ascii_lowercase().contains("hack")
            || family_name.to_ascii_lowercase().contains("code")
        {
            Family::Monospace
        } else {
            Family::SansSerif
        };
        let attrs =
            Attrs::new()
                .family(family)
                .weight(if bold { Weight::BOLD } else { Weight::NORMAL });

        let align = if align_right {
            Some(Align::Right)
        } else {
            Some(Align::Left)
        };

        buffer.set_text(text, &attrs, Shaping::Advanced, align);
        buffer.shape_until_scroll(&mut self.font_system, false);

        let origin_x = (x * scale).round() as i32;
        let origin_y = (y * scale).round() as i32;
        let ct_color = CtColor::rgba(color[0], color[1], color[2], color[3]);

        let pm_w = pixmap.width() as i32;
        let pm_h = pixmap.height() as i32;
        let data = pixmap.data_mut();

        buffer.draw(
            &mut self.font_system,
            &mut self.swash_cache,
            ct_color,
            |gx, gy, w, h, c| {
                let a = c.a();
                if a == 0 {
                    return;
                }
                let src_a = a as f32 / 255.0;
                let src_r = c.r() as f32 * src_a;
                let src_g = c.g() as f32 * src_a;
                let src_b = c.b() as f32 * src_a;
                let inv_a = 1.0 - src_a;

                for dy in 0..h as i32 {
                    let py = origin_y + gy + dy;
                    if py < 0 || py >= pm_h {
                        continue;
                    }
                    for dx in 0..w as i32 {
                        let px = origin_x + gx + dx;
                        if px < 0 || px >= pm_w {
                            continue;
                        }
                        let idx = ((py * pm_w + px) * 4) as usize;
                        // Pixmap stores premultiplied RGBA
                        let dst_r = data[idx] as f32;
                        let dst_g = data[idx + 1] as f32;
                        let dst_b = data[idx + 2] as f32;
                        let dst_a = data[idx + 3] as f32;

                        data[idx] = (src_r + dst_r * inv_a).min(255.0) as u8;
                        data[idx + 1] = (src_g + dst_g * inv_a).min(255.0) as u8;
                        data[idx + 2] = (src_b + dst_b * inv_a).min(255.0) as u8;
                        data[idx + 3] = (a as f32 + dst_a * inv_a).min(255.0) as u8;
                    }
                }
            },
        );
    }
}
