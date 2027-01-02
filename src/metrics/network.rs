use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct NetworkSnapshot {
    pub interface: String,
    pub ipv4: Option<String>,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub is_wifi: bool,
    pub signal_dbm: Option<i32>,
    pub link_speed_mbps: Option<u32>,
}

pub struct NetworkCollector {
    prev_bytes: HashMap<String, (u64, u64)>,
    prev_time: Instant,
}

impl Default for NetworkCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkCollector {
    pub fn new() -> Self {
        Self {
            prev_bytes: read_proc_net_dev(),
            prev_time: Instant::now(),
        }
    }

    pub fn sample(&mut self, preferred: Option<&str>) -> Option<NetworkSnapshot> {
        let now = Instant::now();
        let dt = (now - self.prev_time).as_secs_f64().max(0.05);
        let current = read_proc_net_dev();

        let iface = pick_interface(&current, preferred)?;
        let (rx_now, tx_now) = current.get(&iface).copied().unwrap_or((0, 0));
        let (rx_prev, tx_prev) = self
            .prev_bytes
            .get(&iface)
            .copied()
            .unwrap_or((rx_now, tx_now));

        let rx_rate = rx_now.saturating_sub(rx_prev) as f64 / dt;
        let tx_rate = tx_now.saturating_sub(tx_prev) as f64 / dt;

        self.prev_bytes = current;
        self.prev_time = now;

        let is_wifi = Path::new(&format!("/sys/class/net/{iface}/wireless")).exists();
        let ipv4 = get_ipv4_for_interface(&iface);
        let signal_dbm = if is_wifi {
            read_wifi_signal_dbm(&iface)
        } else {
            None
        };
        let link_speed_mbps = if !is_wifi {
            read_link_speed_mbps(&iface)
        } else {
            None
        };

        Some(NetworkSnapshot {
            interface: iface,
            ipv4,
            rx_bytes_per_sec: rx_rate,
            tx_bytes_per_sec: tx_rate,
            is_wifi,
            signal_dbm,
            link_speed_mbps,
        })
    }
}

fn read_proc_net_dev() -> HashMap<String, (u64, u64)> {
    let mut map = HashMap::new();
    let Ok(content) = fs::read_to_string("/proc/net/dev") else {
        return map;
    };
    for line in content.lines().skip(2) {
        let Some((name_part, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name_part.trim().to_string();
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 9 {
            let rx = cols[0].parse::<u64>().unwrap_or(0);
            let tx = cols[8].parse::<u64>().unwrap_or(0);
            map.insert(name, (rx, tx));
        }
    }
    map
}

fn is_virtual_iface(name: &str) -> bool {
    name == "lo"
        || name.starts_with("docker")
        || name.starts_with("veth")
        || name.starts_with("br-")
        || name.starts_with("virbr")
        || name.starts_with("tailscale")
        || name.starts_with("wg")
}

fn default_route_iface() -> Option<String> {
    let content = fs::read_to_string("/proc/net/route").ok()?;
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 2 && cols[1] == "00000000" {
            return Some(cols[0].to_string());
        }
    }
    None
}

fn pick_interface(all: &HashMap<String, (u64, u64)>, preferred: Option<&str>) -> Option<String> {
    if let Some(p) = preferred {
        if all.contains_key(p) {
            return Some(p.to_string());
        }
    }
    if let Some(def) = default_route_iface() {
        if all.contains_key(&def) && !is_virtual_iface(&def) {
            return Some(def);
        }
    }
    // Otherwise pick an "up" physical interface with most traffic
    let mut candidates: Vec<(&String, u64)> = all
        .iter()
        .filter(|(name, _)| !is_virtual_iface(name))
        .filter(|(name, _)| {
            fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
                .map(|s| s.trim() == "up")
                .unwrap_or(false)
        })
        .map(|(name, (rx, tx))| (name, rx + tx))
        .collect();
    candidates.sort_by_key(|b| std::cmp::Reverse(b.1));
    candidates
        .first()
        .map(|(n, _)| (*n).clone())
        .or_else(|| all.keys().find(|k| !is_virtual_iface(k)).cloned())
}

fn get_ipv4_for_interface(target: &str) -> Option<String> {
    // SAFETY: `getifaddrs` populates `ifap` with a null-terminated linked list of valid
    // `ifaddrs` structs (or returns non-zero). Every pointer (`ifa_name`, `ifa_addr`) is
    // checked for null before dereferencing, and `freeifaddrs` is always called on success.
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return None;
        }
        let mut cur = ifap;
        let mut result = None;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
                let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                if name == target && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    result = Some(ip.to_string());
                    break;
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
        result
    }
}

fn read_wifi_signal_dbm(iface: &str) -> Option<i32> {
    let content = fs::read_to_string("/proc/net/wireless").ok()?;
    parse_wifi_signal_dbm(&content, iface)
}

fn parse_wifi_signal_dbm(content: &str, target: &str) -> Option<i32> {
    for line in content.lines().skip(2) {
        let (name_part, rest) = line.split_once(':')?;
        if name_part.trim() != target {
            continue;
        }
        // cols: status, link, level(dBm), noise
        let level_tok = rest.split_whitespace().nth(2)?;
        let clean = level_tok.trim_end_matches('.');
        return clean.parse::<i32>().ok();
    }
    None
}

fn read_link_speed_mbps(iface: &str) -> Option<u32> {
    let s = fs::read_to_string(format!("/sys/class/net/{iface}/speed")).ok()?;
    let val = s.trim().parse::<i32>().ok()?;
    if val > 0 {
        Some(val as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_wifi_signal_extracts_dbm() {
        let sample = "Inter-| sta-|   Quality        |   Discarded packets\n face | tus | link level noise |  nwid\nwlp3s0: 0000   58.  -52.  -256        0      0      0      0      0        0\n";
        assert_eq!(parse_wifi_signal_dbm(sample, "wlp3s0"), Some(-52));
        assert_eq!(parse_wifi_signal_dbm(sample, "eth0"), None);
    }
}
