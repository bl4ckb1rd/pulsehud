use std::collections::HashMap;
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedValue;

#[derive(Debug, Clone, PartialEq)]
pub struct MediaSnapshot {
    pub player: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub progress: Option<f32>,
}

pub struct MprisCollector {
    conn: Option<Connection>,
}

impl Default for MprisCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl MprisCollector {
    pub fn new() -> Self {
        Self {
            conn: Connection::session().ok(),
        }
    }

    pub fn sample(&mut self) -> Option<MediaSnapshot> {
        if self.conn.is_none() {
            self.conn = Connection::session().ok();
        }
        let conn = self.conn.as_ref()?;
        let dbus = Proxy::new(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .ok()?;
        let names: Vec<String> = dbus.call("ListNames", &()).ok()?;
        let mut fallback: Option<MediaSnapshot> = None;

        for name in names
            .into_iter()
            .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        {
            if let Some(snap) = query_player(conn, &name) {
                if snap.playing {
                    return Some(snap);
                }
                if fallback.is_none() {
                    fallback = Some(snap);
                }
            }
        }
        fallback
    }
}

fn query_player(conn: &Connection, bus_name: &str) -> Option<MediaSnapshot> {
    let proxy = Proxy::new(
        conn,
        bus_name,
        "/org/mpris/MediaPlayer2",
        "org.mpris.MediaPlayer2.Player",
    )
    .ok()?;
    let status: String = proxy.get_property("PlaybackStatus").ok()?;
    let playing = status.eq_ignore_ascii_case("Playing");
    let meta: HashMap<String, OwnedValue> = proxy.get_property("Metadata").ok()?;

    let title = meta
        .get("xesam:title")
        .and_then(|v| v.downcast_ref::<String>().ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }

    let artist = meta
        .get("xesam:artist")
        .and_then(|v| v.downcast_ref::<zbus::zvariant::Array<'_>>().ok())
        .and_then(|arr| {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| v.downcast_ref::<String>().ok())
                .filter(|s| !s.trim().is_empty())
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        })
        .unwrap_or_default();

    let length_us: Option<i64> = meta.get("mpris:length").and_then(|v| {
        v.downcast_ref::<i64>()
            .ok()
            .or_else(|| v.downcast_ref::<u64>().ok().map(|u| u as i64))
    });
    let pos_us: Option<i64> = proxy.get_property("Position").ok();
    let progress = match (pos_us, length_us) {
        (Some(pos), Some(len)) if len > 0 => Some((pos.max(0) as f32 / len as f32).clamp(0.0, 1.0)),
        _ => None,
    };

    let player = bus_name
        .strip_prefix("org.mpris.MediaPlayer2.")
        .unwrap_or(bus_name)
        .split('.')
        .next()
        .unwrap_or("player")
        .to_string();

    Some(MediaSnapshot {
        player,
        title,
        artist,
        playing,
        progress,
    })
}

/// Sends `PlayPause` to the first active MPRIS2 player over the session D-Bus.
pub fn mpris_play_pause() {
    let Ok(conn) = Connection::session() else {
        return;
    };
    let Ok(dbus) = Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return;
    };
    let Ok(names) = dbus.call::<_, _, Vec<String>>("ListNames", &()) else {
        return;
    };
    if let Some(bus_name) = names
        .into_iter()
        .find(|n| n.starts_with("org.mpris.MediaPlayer2."))
    {
        if let Ok(proxy) = Proxy::new(
            &conn,
            bus_name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        ) {
            let _: Result<(), _> = proxy.call("PlayPause", &());
        }
    }
}

pub struct SystemdHealthCollector {
    conn: Option<Connection>,
    last_check: Instant,
    cached_failed: usize,
}

impl Default for SystemdHealthCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemdHealthCollector {
    pub fn new() -> Self {
        Self {
            conn: Connection::session().ok(),
            last_check: Instant::now() - Duration::from_secs(60),
            cached_failed: 0,
        }
    }

    pub fn sample(&mut self) -> usize {
        if self.last_check.elapsed() < Duration::from_secs(10) {
            return self.cached_failed;
        }
        self.last_check = Instant::now();
        if self.conn.is_none() {
            self.conn = Connection::session().ok();
        }
        let Some(conn) = self.conn.as_ref() else {
            self.cached_failed = 0;
            return 0;
        };
        let Ok(proxy) = Proxy::new(
            conn,
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
        ) else {
            self.cached_failed = 0;
            return 0;
        };
        // Returns Vec<(name, desc, load, active, sub, following, path, job_id, job_type, job_path)>
        let states = vec!["failed"];
        let patterns: Vec<&str> = Vec::new();
        type UnitRow = (
            String,
            String,
            String,
            String,
            String,
            String,
            zbus::zvariant::OwnedObjectPath,
            u32,
            String,
            zbus::zvariant::OwnedObjectPath,
        );
        self.cached_failed = proxy
            .call::<_, _, Vec<UnitRow>>("ListUnitsByPatterns", &(states, patterns))
            .map(|units| units.len())
            .unwrap_or(0);
        self.cached_failed
    }
}
