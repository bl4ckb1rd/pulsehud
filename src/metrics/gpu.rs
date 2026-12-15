use crate::metrics::hwmon::{read_i64, read_trimmed};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct GpuSnapshot {
    pub name: String,
    pub busy_percent: f32,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub sclk_mhz: Option<u32>,
    pub temp_c: Option<f32>,
    pub power_watts: Option<f32>,
    pub fan_rpm: Option<u32>,
}

pub struct GpuCollector {
    device_dir: Option<PathBuf>,
    hwmon_dir: Option<PathBuf>,
    vendor_label: String,
}

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCollector {
    pub fn new() -> Self {
        let Some((device_dir, vendor_label)) = find_primary_gpu() else {
            return Self {
                device_dir: None,
                hwmon_dir: None,
                vendor_label: "GPU".into(),
            };
        };
        let hwmon_dir = find_nested_hwmon(&device_dir);
        Self {
            device_dir: Some(device_dir),
            hwmon_dir,
            vendor_label,
        }
    }

    pub fn sample(&self) -> Option<GpuSnapshot> {
        let dev = self.device_dir.as_ref()?;

        let busy_percent = read_i64(&dev.join("gpu_busy_percent"))
            .unwrap_or(0)
            .clamp(0, 100) as f32;

        let vram_used_bytes = read_i64(&dev.join("mem_info_vram_used"))
            .unwrap_or(0)
            .max(0) as u64;
        let vram_total_bytes = read_i64(&dev.join("mem_info_vram_total"))
            .unwrap_or(0)
            .max(0) as u64;
        let sclk_mhz = read_active_sclk_mhz(&dev.join("pp_dpm_sclk"));

        let (temp_c, power_watts, fan_rpm) = if let Some(hw) = &self.hwmon_dir {
            let temp = read_i64(&hw.join("temp1_input")).map(|v| v as f32 / 1000.0);
            let power = read_i64(&hw.join("power1_average"))
                .or_else(|| read_i64(&hw.join("power1_input")))
                .map(|uw| uw as f32 / 1_000_000.0);
            let fan = read_i64(&hw.join("fan1_input")).map(|r| r.max(0) as u32);
            (temp, power, fan)
        } else {
            (None, None, None)
        };

        Some(GpuSnapshot {
            name: self.vendor_label.clone(),
            busy_percent,
            vram_used_bytes,
            vram_total_bytes,
            sclk_mhz,
            temp_c,
            power_watts,
            fan_rpm,
        })
    }
}

fn find_primary_gpu() -> Option<(PathBuf, String)> {
    let entries = fs::read_dir("/sys/class/drm").ok()?;
    let mut cards: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            name.starts_with("card") && !name.contains('-')
        })
        .collect();
    cards.sort();

    for card in cards {
        let dev = card.join("device");
        let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
        if dev.join("gpu_busy_percent").exists() || vendor == "0x1002" {
            let label = match vendor.as_str() {
                "0x1002" => "AMD Radeon".into(),
                "0x8086" => "Intel GPU".into(),
                "0x10de" => "NVIDIA GPU".into(),
                _ => "GPU".into(),
            };
            return Some((dev, label));
        }
    }
    None
}

fn find_nested_hwmon(device_dir: &Path) -> Option<PathBuf> {
    let hwmon_root = device_dir.join("hwmon");
    let entries = fs::read_dir(hwmon_root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn read_active_sclk_mhz(path: &Path) -> Option<u32> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        if line.contains('*') {
            // e.g. "1: 1000Mhz *"
            for tok in line.split_whitespace() {
                let lower = tok.to_ascii_lowercase();
                if let Some(num) = lower.strip_suffix("mhz") {
                    if let Ok(mhz) = num.parse::<u32>() {
                        return Some(mhz);
                    }
                }
            }
        }
    }
    None
}
