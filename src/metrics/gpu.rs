use crate::metrics::gpu_nvml::NvmlLibrary;
use crate::metrics::hwmon::{read_i64, read_trimmed};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct GpuSnapshot {
    pub id: String,
    pub name: String,
    pub busy_percent: f32,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub sclk_mhz: Option<u32>,
    pub temp_c: Option<f32>,
    pub power_watts: Option<f32>,
    pub fan_rpm: Option<u32>,
}

enum GpuSource {
    Nvml {
        index: usize,
    },
    Sysfs {
        id: String,
        name: String,
        device_dir: PathBuf,
        hwmon_dir: Option<PathBuf>,
        kind: SysfsGpuKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SysfsGpuKind {
    Amd,
    Intel,
    Generic,
}

pub struct GpuCollector {
    nvml: Option<NvmlLibrary>,
    sources: Vec<GpuSource>,
}

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCollector {
    pub fn new() -> Self {
        let mut sources = Vec::new();
        let nvml = NvmlLibrary::try_new();
        let has_nvml = nvml.is_some();

        // Priority 1: NVIDIA NVML (discrete GPUs with full telemetry)
        if let Some(ref lib) = nvml {
            for idx in 0..lib.devices.len() {
                sources.push(GpuSource::Nvml { index: idx });
            }
        }

        // Priority 2–4: DRM sysfs (AMD amdgpu, Intel i915/xe, Generic/nouveau)
        let mut amd_sources = Vec::new();
        let mut intel_sources = Vec::new();
        let mut generic_sources = Vec::new();

        for (card_name, dev) in discover_drm_cards() {
            let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
            let hwmon_dir = find_nested_hwmon(&dev);

            match vendor.as_str() {
                "0x1002" => {
                    if dev.join("gpu_busy_percent").exists() || hwmon_dir.is_some() {
                        amd_sources.push(GpuSource::Sysfs {
                            id: format!("amd:{card_name}"),
                            name: "AMD Radeon".into(),
                            device_dir: dev,
                            hwmon_dir,
                            kind: SysfsGpuKind::Amd,
                        });
                    }
                }
                "0x8086" => {
                    let has_freq = find_intel_act_freq(&dev).is_some();
                    if dev.join("gpu_busy_percent").exists() || has_freq || hwmon_dir.is_some() {
                        intel_sources.push(GpuSource::Sysfs {
                            id: format!("intel:{card_name}"),
                            name: "Intel GPU".into(),
                            device_dir: dev,
                            hwmon_dir,
                            kind: SysfsGpuKind::Intel,
                        });
                    }
                }
                "0x10de" => {
                    // Skip duplicate DRM entry when NVML already covers NVIDIA GPUs.
                    if !has_nvml && (dev.join("gpu_busy_percent").exists() || hwmon_dir.is_some()) {
                        generic_sources.push(GpuSource::Sysfs {
                            id: format!("nvidia:{card_name}"),
                            name: "NVIDIA GPU".into(),
                            device_dir: dev,
                            hwmon_dir,
                            kind: SysfsGpuKind::Generic,
                        });
                    }
                }
                _ => {
                    if dev.join("gpu_busy_percent").exists() {
                        generic_sources.push(GpuSource::Sysfs {
                            id: format!("drm:{card_name}"),
                            name: "GPU".into(),
                            device_dir: dev,
                            hwmon_dir,
                            kind: SysfsGpuKind::Generic,
                        });
                    }
                }
            }
        }

        sources.extend(amd_sources);
        sources.extend(intel_sources);
        sources.extend(generic_sources);

        Self { nvml, sources }
    }

    /// Returns `(id, display_name)` for every detected GPU in priority order.
    pub fn available_gpus(&self) -> Vec<(String, String)> {
        self.sources
            .iter()
            .filter_map(|src| match src {
                GpuSource::Nvml { index } => self
                    .nvml
                    .as_ref()
                    .and_then(|lib| lib.devices.get(*index))
                    .map(|d| (d.id.clone(), d.name.clone())),
                GpuSource::Sysfs { id, name, .. } => Some((id.clone(), name.clone())),
            })
            .collect()
    }

    /// Samples GPUs matching `selected`:
    /// - empty slice: auto-select the single highest-priority GPU
    /// - contains `"all"`: sample all detected GPUs
    /// - otherwise: sample GPUs whose `id` is listed (case-insensitive)
    pub fn sample(&self, selected: &[String]) -> Vec<GpuSnapshot> {
        let indices = select_gpu_indices(&self.available_gpus(), selected);
        let mut out = Vec::with_capacity(indices.len());
        for i in indices {
            if let Some(snap) = self.sample_source(&self.sources[i]) {
                out.push(snap);
            }
        }
        out
    }

    fn sample_source(&self, src: &GpuSource) -> Option<GpuSnapshot> {
        match src {
            GpuSource::Nvml { index } => {
                let lib = self.nvml.as_ref()?;
                let dev = lib.devices.get(*index)?;
                Some(lib.sample_device(dev))
            }
            GpuSource::Sysfs {
                id,
                name,
                device_dir,
                hwmon_dir,
                kind,
            } => {
                let busy_percent = read_i64(&device_dir.join("gpu_busy_percent"))
                    .unwrap_or(0)
                    .clamp(0, 100) as f32;

                let vram_used_bytes = read_i64(&device_dir.join("mem_info_vram_used"))
                    .unwrap_or(0)
                    .max(0) as u64;
                let vram_total_bytes = read_i64(&device_dir.join("mem_info_vram_total"))
                    .unwrap_or(0)
                    .max(0) as u64;

                let sclk_mhz = match kind {
                    SysfsGpuKind::Intel => find_intel_act_freq(device_dir),
                    SysfsGpuKind::Amd | SysfsGpuKind::Generic => {
                        read_active_sclk_mhz(&device_dir.join("pp_dpm_sclk"))
                    }
                };

                let (temp_c, power_watts, fan_rpm) = if let Some(hw) = hwmon_dir {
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
                    id: id.clone(),
                    name: name.clone(),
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
    }
}

pub fn select_gpu_indices(available: &[(String, String)], selected: &[String]) -> Vec<usize> {
    if available.is_empty() {
        return Vec::new();
    }
    if selected.is_empty() {
        return vec![0];
    }
    if selected.iter().any(|s| s.eq_ignore_ascii_case("all")) {
        return (0..available.len()).collect();
    }
    let mut indices = Vec::new();
    for (idx, (id, _)) in available.iter().enumerate() {
        if selected.iter().any(|s| s.eq_ignore_ascii_case(id)) {
            indices.push(idx);
        }
    }
    indices
}

pub fn shorten_gpu_name(name: &str) -> String {
    name.replace("NVIDIA GeForce ", "NVIDIA ")
        .replace("AMD Radeon ", "AMD ")
}

fn discover_drm_cards() -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut cards: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name().and_then(|s| s.to_str())?.to_string();
            if name.starts_with("card") && !name.contains('-') {
                Some((name, p.join("device")))
            } else {
                None
            }
        })
        .collect();
    cards.sort_by(|a, b| a.0.cmp(&b.0));
    cards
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

fn find_intel_act_freq(device_dir: &Path) -> Option<u32> {
    // Support both legacy i915 and newer xe sysfs layouts.
    let candidates = [
        device_dir.join("gt_act_freq_mhz"),
        device_dir.join("tile0/gt0/freq0/act_freq"),
        device_dir.join("gt/gt0/rps_act_freq_mhz"),
    ];
    for path in &candidates {
        if let Some(v) = read_i64(path) {
            if v >= 0 {
                return Some(v as u32);
            }
        }
    }
    None
}

fn read_active_sclk_mhz(path: &Path) -> Option<u32> {
    let content = fs::read_to_string(path).ok()?;
    parse_active_sclk_mhz(&content)
}

fn parse_active_sclk_mhz(content: &str) -> Option<u32> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_active_sclk_handles_valid_and_malformed() {
        let sample = "0: 500Mhz\n1: 1200Mhz *\n2: 2400Mhz\n";
        assert_eq!(parse_active_sclk_mhz(sample), Some(1200));
        assert_eq!(parse_active_sclk_mhz("garbage * text"), None);
        assert_eq!(parse_active_sclk_mhz(""), None);
    }

    #[test]
    fn select_gpu_indices_handles_modes() {
        let avail = vec![
            ("nvidia:0".into(), "NVIDIA RTX 4080".into()),
            ("intel:card0".into(), "Intel GPU".into()),
        ];
        assert_eq!(select_gpu_indices(&avail, &[]), vec![0]);
        assert_eq!(select_gpu_indices(&avail, &["all".into()]), vec![0, 1]);
        assert_eq!(select_gpu_indices(&avail, &["INTEL:CARD0".into()]), vec![1]);
        assert_eq!(
            select_gpu_indices(&avail, &["nonexistent".into()]),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn shorten_gpu_name_handles_utf8_and_prefixes() {
        assert_eq!(
            shorten_gpu_name("NVIDIA GeForce RTX 4080"),
            "NVIDIA RTX 4080"
        );
        assert_eq!(shorten_gpu_name("AMD Radeon RX 7800 XT"), "AMD RX 7800 XT");
        assert_eq!(shorten_gpu_name("Intel® Arc™ B580"), "Intel® Arc™ B580");
    }
}
