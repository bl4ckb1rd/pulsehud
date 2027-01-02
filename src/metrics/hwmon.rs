use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct TempSensor {
    pub chip: String,
    pub label: String,
    pub celsius: f32,
}

#[derive(Debug, Clone)]
pub struct FanSensor {
    pub chip: String,
    pub label: String,
    pub rpm: u32,
}

#[derive(Debug, Clone)]
pub struct BatteryInfo {
    pub percent: u8,
    pub status: String,
    pub power_watts: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct HwmonSnapshot {
    pub temps: Vec<TempSensor>,
    pub fans: Vec<FanSensor>,
    pub battery: Option<BatteryInfo>,
    pub usbc_watts: Option<f32>,
    pub cpu_temp_c: Option<f32>,
}

struct TempProbe {
    chip: String,
    label: String,
    input_path: PathBuf,
    is_cpu: bool,
}

struct FanProbe {
    chip: String,
    label: String,
    input_path: PathBuf,
}

struct UsbcProbe {
    voltage_path: PathBuf,
    current_path: PathBuf,
}

pub struct HwmonCollector {
    temps: Vec<TempProbe>,
    fans: Vec<FanProbe>,
    usbc: Vec<UsbcProbe>,
    battery_dir: Option<PathBuf>,
}

impl Default for HwmonCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl HwmonCollector {
    pub fn new() -> Self {
        let mut temps = Vec::new();
        let mut fans = Vec::new();
        let mut usbc = Vec::new();

        if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
            let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            dirs.sort();

            for dir in dirs {
                let chip = read_trimmed(&dir.join("name")).unwrap_or_else(|| "unknown".into());
                let is_cpu = chip == "k10temp" || chip == "coretemp" || chip == "zenpower";

                // Temps: temp1_input .. temp16_input
                for i in 1..=16 {
                    let input_path = dir.join(format!("temp{i}_input"));
                    if !input_path.exists() {
                        continue;
                    }
                    let label = read_trimmed(&dir.join(format!("temp{i}_label")))
                        .unwrap_or_else(|| format!("temp{i}"));
                    temps.push(TempProbe {
                        chip: chip.clone(),
                        label,
                        input_path,
                        is_cpu,
                    });
                }

                // Fans: fan1_input .. fan8_input
                for i in 1..=8 {
                    let input_path = dir.join(format!("fan{i}_input"));
                    if !input_path.exists() {
                        continue;
                    }
                    let label = read_trimmed(&dir.join(format!("fan{i}_label")))
                        .unwrap_or_else(|| format!("Fan {i}"));
                    fans.push(FanProbe {
                        chip: chip.clone(),
                        label,
                        input_path,
                    });
                }

                // USB-C PD wattage (ucsi_source_psy_*)
                if chip.starts_with("ucsi_source_psy") {
                    usbc.push(UsbcProbe {
                        voltage_path: dir.join("in0_input"),
                        current_path: dir.join("curr1_input"),
                    });
                }
            }
        }

        // Drop dummy acpi_fan (often stuck at 0 RPM) when real hardware fans exist
        if fans.iter().any(|f| f.chip != "acpi_fan") {
            fans.retain(|f| f.chip != "acpi_fan");
        }

        let battery_dir = discover_battery_dir();

        Self {
            temps,
            fans,
            usbc,
            battery_dir,
        }
    }

    pub fn sample(&self) -> HwmonSnapshot {
        let mut snap = HwmonSnapshot::default();

        for probe in &self.temps {
            if let Some(raw) = read_i64(&probe.input_path) {
                let c = raw as f32 / 1000.0;
                if c > 0.0 && c < 140.0 {
                    if snap.cpu_temp_c.is_none() && probe.is_cpu {
                        snap.cpu_temp_c = Some(c);
                    }
                    snap.temps.push(TempSensor {
                        chip: probe.chip.clone(),
                        label: probe.label.clone(),
                        celsius: c,
                    });
                }
            }
        }

        for probe in &self.fans {
            if let Some(rpm) = read_i64(&probe.input_path) {
                if (0..30_000).contains(&rpm) {
                    snap.fans.push(FanSensor {
                        chip: probe.chip.clone(),
                        label: probe.label.clone(),
                        rpm: rpm as u32,
                    });
                }
            }
        }

        for probe in &self.usbc {
            let mv = read_i64(&probe.voltage_path).unwrap_or(0);
            let ma = read_i64(&probe.current_path).unwrap_or(0);
            let w = (mv as f32 / 1000.0) * (ma as f32 / 1000.0);
            if w > 0.5 {
                snap.usbc_watts = Some(snap.usbc_watts.map_or(w, |prev| prev.max(w)));
            }
        }

        snap.battery = self.battery_dir.as_deref().and_then(read_battery_from_dir);
        snap
    }

    pub fn sample_cpu_temp(&self) -> HwmonSnapshot {
        let mut snap = HwmonSnapshot::default();
        for probe in &self.temps {
            if !probe.is_cpu {
                continue;
            }
            if let Some(raw) = read_i64(&probe.input_path) {
                let c = raw as f32 / 1000.0;
                if c > 0.0 && c < 140.0 {
                    snap.cpu_temp_c = Some(c);
                    break;
                }
            }
        }
        snap
    }
}

pub fn read_hwmon() -> HwmonSnapshot {
    HwmonCollector::new().sample()
}

fn discover_battery_dir() -> Option<PathBuf> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = read_trimmed(&path.join("type")).unwrap_or_default();
        if kind != "Battery" {
            continue;
        }
        let name = path.file_name()?.to_string_lossy();
        if name.starts_with("BAT") {
            return Some(path);
        }
    }
    None
}

fn read_battery_from_dir(path: &Path) -> Option<BatteryInfo> {
    let capacity = read_i64(&path.join("capacity"))? as u8;
    let status = read_trimmed(&path.join("status")).unwrap_or_else(|| "Unknown".into());
    let power_uw = read_i64(&path.join("power_now")).or_else(|| {
        let cur = read_i64(&path.join("current_now"))?;
        let volt = read_i64(&path.join("voltage_now"))?;
        Some((cur as i128 * volt as i128 / 1_000_000) as i64)
    });
    let power_watts = power_uw.map(|uw| (uw.abs() as f32) / 1_000_000.0);
    Some(BatteryInfo {
        percent: capacity,
        status,
        power_watts,
    })
}

/// Curated compact list of the most useful temperatures for the HUD.
pub fn curated_temps(temps: &[TempSensor]) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = Vec::new();

    // Priority sensors
    let mut add_first = |display: &str, pred: &dyn Fn(&TempSensor) -> bool| {
        if let Some(t) = temps.iter().find(|t| pred(t)) {
            out.push((display.into(), t.celsius));
        }
    };

    add_first("CPU", &|t| {
        t.chip == "k10temp" || t.chip == "coretemp" || t.chip == "zenpower"
    });
    add_first("GPU", &|t| t.chip == "amdgpu" && t.label == "edge");
    add_first("NVMe", &|t| t.chip == "nvme" && t.label == "Composite");
    add_first("Wi-Fi", &|t| {
        t.chip.starts_with("mt79") || t.chip.starts_with("iwlwifi")
    });
    drop(add_first);
    if out.len() < 4 {
        if let Some(t) = temps.iter().find(|t| t.chip == "acpitz") {
            out.push(("ACPI".into(), t.celsius));
        }
    }

    // Fallback if nothing matched
    if out.is_empty() {
        for t in temps.iter().take(4) {
            out.push((format!("{}:{}", t.chip, t.label), t.celsius));
        }
    }

    out
}

pub fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

pub fn read_i64(path: &Path) -> Option<i64> {
    read_trimmed(path)?.parse::<i64>().ok()
}
