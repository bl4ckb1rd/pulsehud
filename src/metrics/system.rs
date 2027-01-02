use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct CpuSnapshot {
    pub total_percent: f32,
    pub per_core: Vec<f32>,
    pub freq_ghz: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct MemorySnapshot {
    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct DiskSnapshot {
    pub mount: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DiskIoSnapshot {
    pub read_bytes_per_sec: f64,
    pub write_bytes_per_sec: f64,
}

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: i32,
    pub name: String,
    pub cpu_percent: f32,
    pub mem_mb: f32,
}

#[derive(Debug, Clone)]
pub struct HostInfo {
    pub hostname: String,
    pub kernel: String,
    pub uptime_secs: u64,
    pub load_avg: (f32, f32, f32),
}

#[derive(Debug, Clone, Copy, Default)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

pub struct SystemCollector {
    prev_total: CpuTimes,
    prev_cores: Vec<CpuTimes>,
    prev_proc_ticks: HashMap<i32, u64>,
    prev_disk_sectors: (u64, u64),
    prev_disk_time: Instant,
    hostname: String,
    kernel: String,
    page_size: u64,
}

impl Default for SystemCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemCollector {
    pub fn new() -> Self {
        let (prev_total, prev_cores) = read_cpu_times();
        let hostname = fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "linux".into());
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().split('-').next().unwrap_or(s.trim()).to_string())
            .unwrap_or_default();
        // SAFETY: `sysconf(_SC_PAGESIZE)` is a thread-safe POSIX query with no pointer arguments.
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE).max(4096) as u64 };
        let prev_proc_ticks = read_all_proc_cpu_ticks();
        let prev_disk_sectors = read_proc_diskstats_sectors();
        let prev_disk_time = Instant::now();

        Self {
            prev_total,
            prev_cores,
            prev_proc_ticks,
            prev_disk_sectors,
            prev_disk_time,
            hostname,
            kernel,
            page_size,
        }
    }

    pub fn sample_disk_io(&mut self) -> DiskIoSnapshot {
        let now = Instant::now();
        let dt = (now - self.prev_disk_time).as_secs_f64().max(0.05);
        let cur = read_proc_diskstats_sectors();
        let read_bytes_per_sec = cur.0.saturating_sub(self.prev_disk_sectors.0) as f64 * 512.0 / dt;
        let write_bytes_per_sec =
            cur.1.saturating_sub(self.prev_disk_sectors.1) as f64 * 512.0 / dt;
        self.prev_disk_sectors = cur;
        self.prev_disk_time = now;
        DiskIoSnapshot {
            read_bytes_per_sec,
            write_bytes_per_sec,
        }
    }

    pub fn sample_host(&self) -> HostInfo {
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0) as u64;

        let load_avg = fs::read_to_string("/proc/loadavg")
            .ok()
            .map(|s| {
                let mut it = s.split_whitespace();
                let a = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                let b = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                let c = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                (a, b, c)
            })
            .unwrap_or((0.0, 0.0, 0.0));

        HostInfo {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            uptime_secs,
            load_avg,
        }
    }

    pub fn sample_cpu(&mut self) -> (CpuSnapshot, u64) {
        let (now_total, now_cores) = read_cpu_times();
        let total_delta = now_total.total.saturating_sub(self.prev_total.total);
        let total_percent = cpu_percent(self.prev_total, now_total);

        let per_core: Vec<f32> = now_cores
            .iter()
            .enumerate()
            .map(|(i, &cur)| {
                let prev = self.prev_cores.get(i).copied().unwrap_or(cur);
                cpu_percent(prev, cur)
            })
            .collect();

        self.prev_total = now_total;
        self.prev_cores = now_cores;

        let freq_ghz = read_cpu_freq_ghz();
        (
            CpuSnapshot {
                total_percent,
                per_core,
                freq_ghz,
            },
            total_delta,
        )
    }

    pub fn sample_memory(&self) -> MemorySnapshot {
        let mut total_kb = 0u64;
        let mut avail_kb = 0u64;
        let mut swap_total_kb = 0u64;
        let mut swap_free_kb = 0u64;

        if let Ok(content) = fs::read_to_string("/proc/meminfo") {
            for line in content.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    let val = v
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    match k {
                        "MemTotal" => total_kb = val,
                        "MemAvailable" => avail_kb = val,
                        "SwapTotal" => swap_total_kb = val,
                        "SwapFree" => swap_free_kb = val,
                        _ => {}
                    }
                }
            }
        }

        let used_kb = total_kb.saturating_sub(avail_kb);
        let swap_used_kb = swap_total_kb.saturating_sub(swap_free_kb);
        MemorySnapshot {
            ram_used_bytes: used_kb.saturating_mul(1024),
            ram_total_bytes: total_kb.saturating_mul(1024),
            swap_used_bytes: swap_used_kb.saturating_mul(1024),
            swap_total_bytes: swap_total_kb.saturating_mul(1024),
        }
    }

    pub fn sample_disks(&self, mounts: &[String]) -> Vec<DiskSnapshot> {
        let mut out = Vec::new();
        let mut seen_fsids: HashSet<u64> = HashSet::new();
        let mut seen_totals: HashSet<(u64, u64)> = HashSet::new();

        for mount in mounts {
            let Ok(cpath) = CString::new(mount.as_str()) else {
                continue;
            };
            // SAFETY: `cpath` is a valid NUL-terminated CString and `stat` is a zero-initialized
            // POD `libc::statvfs` struct whose fields are only read when `statvfs` returns 0.
            unsafe {
                let mut stat: libc::statvfs = std::mem::zeroed();
                if libc::statvfs(cpath.as_ptr(), &mut stat) == 0 && stat.f_blocks > 0 {
                    let fsid = stat.f_fsid as u64;
                    if fsid != 0 && !seen_fsids.insert(fsid) {
                        continue;
                    }
                    let frsize = stat.f_frsize as u64;
                    let total = stat.f_blocks.saturating_mul(frsize);
                    let avail = stat.f_bavail.saturating_mul(frsize);
                    // Collapse Btrfs/ZFS subvolumes sharing the same underlying pool
                    if !seen_totals.insert((total, stat.f_bfree.saturating_mul(frsize))) {
                        continue;
                    }
                    let used = total.saturating_sub(avail);
                    out.push(DiskSnapshot {
                        mount: mount.clone(),
                        used_bytes: used,
                        total_bytes: total,
                    });
                }
            }
        }
        out
    }

    pub fn sample_top_processes(
        &mut self,
        total_cpu_delta: u64,
        num_cores: usize,
        limit: usize,
    ) -> Vec<ProcessEntry> {
        let mut new_ticks = HashMap::new();
        let mut procs = Vec::new();
        let denom = total_cpu_delta.max(1) as f32;
        let cores = num_cores.max(1) as f32;

        let Ok(entries) = fs::read_dir("/proc") else {
            return procs;
        };

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<i32>() else {
                continue;
            };
            let stat_path = entry.path().join("stat");
            let Ok(stat) = fs::read_to_string(stat_path) else {
                continue;
            };
            let Some((open, close)) = stat.find('(').zip(stat.rfind(')')) else {
                continue;
            };
            let name = stat[open + 1..close].to_string();
            let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
            if rest.len() < 22 {
                continue;
            }
            let utime = rest[11].parse::<u64>().unwrap_or(0);
            let stime = rest[12].parse::<u64>().unwrap_or(0);
            let rss_pages = rest[21].parse::<u64>().unwrap_or(0);
            let ticks = utime + stime;
            new_ticks.insert(pid, ticks);

            let prev = self.prev_proc_ticks.get(&pid).copied().unwrap_or(ticks);
            let delta = ticks.saturating_sub(prev) as f32;
            let cpu_percent = (delta / denom) * 100.0 * cores;
            let mem_mb = (rss_pages * self.page_size) as f32 / (1024.0 * 1024.0);

            if cpu_percent > 0.05 || mem_mb > 30.0 {
                procs.push(ProcessEntry {
                    pid,
                    name,
                    cpu_percent,
                    mem_mb,
                });
            }
        }

        self.prev_proc_ticks = new_ticks;
        procs.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    b.mem_mb
                        .partial_cmp(&a.mem_mb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        procs.truncate(limit);
        procs
    }
}

fn read_cpu_times() -> (CpuTimes, Vec<CpuTimes>) {
    let mut total = CpuTimes::default();
    let mut cores = Vec::new();
    let Ok(content) = fs::read_to_string("/proc/stat") else {
        return (total, cores);
    };
    for line in content.lines() {
        if !line.starts_with("cpu") {
            break;
        }
        let mut parts = line.split_whitespace();
        let label = parts.next().unwrap_or("");
        let nums: Vec<u64> = parts.filter_map(|s| s.parse().ok()).collect();
        if nums.len() < 4 {
            continue;
        }
        let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
        let sum: u64 = nums.iter().sum();
        let t = CpuTimes { idle, total: sum };
        if label == "cpu" {
            total = t;
        } else {
            cores.push(t);
        }
    }
    (total, cores)
}

fn cpu_percent(prev: CpuTimes, cur: CpuTimes) -> f32 {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let di = cur.idle.saturating_sub(prev.idle);
    let busy = dt.saturating_sub(di);
    ((busy as f32 / dt as f32) * 100.0).clamp(0.0, 100.0)
}

fn read_cpu_freq_ghz() -> Option<f32> {
    // Average across online cores' scaling_cur_freq (in kHz)
    let mut sum_khz = 0u64;
    let mut count = 0u64;
    for i in 0..128 {
        let p = format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq");
        let Ok(s) = fs::read_to_string(p) else {
            if i == 0 {
                break;
            }
            continue;
        };
        if let Ok(khz) = s.trim().parse::<u64>() {
            sum_khz += khz;
            count += 1;
        }
    }
    if count > 0 {
        return Some((sum_khz as f32 / count as f32) / 1_000_000.0);
    }
    None
}

fn read_all_proc_cpu_ticks() -> HashMap<i32, u64> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        if rest.len() >= 13 {
            let u = rest[11].parse::<u64>().unwrap_or(0);
            let s = rest[12].parse::<u64>().unwrap_or(0);
            map.insert(pid, u + s);
        }
    }
    map
}

fn read_proc_diskstats_sectors() -> (u64, u64) {
    let Ok(content) = fs::read_to_string("/proc/diskstats") else {
        return (0, 0);
    };
    parse_diskstats_sectors(&content)
}

fn is_physical_disk(name: &str) -> bool {
    if name.starts_with("nvme") {
        // Whole device is e.g. "nvme0n1", partition has "p1" suffix.
        name.contains('n') && !name.rsplit('n').next().unwrap_or("").contains('p')
    } else if name.starts_with("mmcblk") {
        !name.contains('p')
    } else if name.starts_with("sd") || name.starts_with("vd") {
        name.bytes().all(|b| b.is_ascii_alphabetic())
    } else {
        false
    }
}

fn parse_diskstats_sectors(content: &str) -> (u64, u64) {
    let mut read_sectors = 0_u64;
    let mut write_sectors = 0_u64;
    for line in content.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 10 && is_physical_disk(cols[2]) {
            read_sectors = read_sectors.saturating_add(cols[5].parse::<u64>().unwrap_or(0));
            write_sectors = write_sectors.saturating_add(cols[9].parse::<u64>().unwrap_or(0));
        }
    }
    (read_sectors, write_sectors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_diskstats_sums_whole_disks_only() {
        let sample = "\
 259       0 nvme0n1 100 0 2000 0 50 0 1000 0 0 0 0\n\
 259       1 nvme0n1p1 100 0 2000 0 50 0 1000 0 0 0 0\n\
   8       0 sda 20 0 500 0 10 0 250 0 0 0 0\n\
   8       1 sda1 20 0 500 0 10 0 250 0 0 0 0\n";
        assert_eq!(parse_diskstats_sectors(sample), (2500, 1250));
    }
}
