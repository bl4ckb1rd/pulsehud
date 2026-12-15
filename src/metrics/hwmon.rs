use std::fs;
use std::path::Path;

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

pub fn read_hwmon() -> HwmonSnapshot {
    let mut snap = HwmonSnapshot::default();
    let Ok(entries) = fs::read_dir("/sys/class/hwmon") else {
        return snap;
    };

    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();

    for dir in dirs {
        let chip = read_trimmed(&dir.join("name")).unwrap_or_else(|| "unknown".into());

        // Temps: temp1_input .. temp16_input
        for i in 1..=16 {
            let input_path = dir.join(format!("temp{i}_input"));
            if !input_path.exists() {
                continue;
            }
            if let Some(raw) = read_i64(&input_path) {
                let c = raw as f32 / 1000.0;
                if c > 0.0 && c < 140.0 {
                    let label = read_trimmed(&dir.join(format!("temp{i}_label")))
                        .unwrap_or_else(|| format!("temp{i}"));

                    // Pick CPU package temp
                    if snap.cpu_temp_c.is_none()
                        && (chip == "k10temp" || chip == "coretemp" || chip == "zenpower")
                    {
                        snap.cpu_temp_c = Some(c);
                    }

                    snap.temps.push(TempSensor {
                        chip: chip.clone(),
                        label,
                        celsius: c,
                    });
                }
            }
        }

        // Fans: fan1_input .. fan8_input
        for i in 1..=8 {
            let input_path = dir.join(format!("fan{i}_input"));
            if !input_path.exists() {
                continue;
            }
            if let Some(rpm) = read_i64(&input_path) {
                if (0..30_000).contains(&rpm) {
                    let label = read_trimmed(&dir.join(format!("fan{i}_label")))
                        .unwrap_or_else(|| format!("Fan {i}"));
                    snap.fans.push(FanSensor {
                        chip: chip.clone(),
                        label,
                        rpm: rpm as u32,
                    });
                }
            }
        }

        // USB-C PD wattage (ucsi_source_psy_*)
        if chip.starts_with("ucsi_source_psy") {
            let mv = read_i64(&dir.join("in0_input")).unwrap_or(0);
            let ma = read_i64(&dir.join("curr1_input")).unwrap_or(0);
            let w = (mv as f32 / 1000.0) * (ma as f32 / 1000.0);
            if w > 0.5 {
                snap.usbc_watts = Some(snap.usbc_watts.map_or(w, |prev| prev.max(w)));
            }
        }
    }

    // Drop dummy acpi_fan (often stuck at 0 RPM) when real hardware fans exist
    if snap.fans.iter().any(|f| f.chip != "acpi_fan") {
        snap.fans.retain(|f| f.chip != "acpi_fan");
    }

    // Battery from /sys/class/power_supply/BAT*
    snap.battery = read_battery();

    snap
}

fn read_battery() -> Option<BatteryInfo> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = read_trimmed(&path.join("type")).unwrap_or_default();
        if kind != "Battery" {
            continue;
        }
        let name = path.file_name()?.to_string_lossy();
        if !name.starts_with("BAT") {
            continue;
        }
        let capacity = read_i64(&path.join("capacity"))? as u8;
        let status = read_trimmed(&path.join("status")).unwrap_or_else(|| "Unknown".into());
        let power_uw = read_i64(&path.join("power_now")).or_else(|| {
            let cur = read_i64(&path.join("current_now"))?;
            let volt = read_i64(&path.join("voltage_now"))?;
            Some((cur as i128 * volt as i128 / 1_000_000) as i64)
        });
        let power_watts = power_uw.map(|uw| (uw.abs() as f32) / 1_000_000.0);
        return Some(BatteryInfo {
            percent: capacity,
            status,
            power_watts,
        });
    }
    None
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
