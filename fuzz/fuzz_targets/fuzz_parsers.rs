#![no_main]

use libfuzzer_sys::fuzz_target;
use pulsehud::config::{parse_hex_color, Config};
use pulsehud::render::truncate_chars;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        // Fuzz hex color parser with arbitrary UTF-8
        let _ = parse_hex_color(s);

        // Fuzz UTF-8 truncation helper
        let _ = truncate_chars(s, 10, false);
        let _ = truncate_chars(s, 18, true);

        // Fuzz TOML config deserialization + sanitization
        if let Ok(mut cfg) = toml::from_str::<Config>(s) {
            cfg.sanitize();
            assert!((220..=800).contains(&cfg.window.width));
            assert!((200..=60_000).contains(&cfg.window.refresh_ms));
            assert!(cfg.modules.disk_mounts.len() <= 16);
        }
    }
});
