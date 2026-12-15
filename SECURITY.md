# Security Policy

## Security Model

PulseHUD is designed with a minimal attack surface:

- **No elevated privileges:** Runs entirely as an unprivileged user process.
- **No network listeners or outbound connections:** Never opens sockets or phones home.
- **Read-only telemetry:** Reads system metrics directly from `/proc`, `/sys/class/hwmon`, `/sys/class/drm`, and `/sys/class/power_supply` without spawning shell commands.
- **Bounded configuration:** Numeric values loaded from `~/.config/pulsehud/config.toml` are clamped to safe limits before allocation, and config writes from the tray menu are performed atomically via temp-file rename.
- **Minimal `unsafe` footprint:** Limited to four standard POSIX `libc` calls (`getifaddrs`, `sysconf`, `statvfs`, `poll`), all null-checked and scoped.
- **Systemd sandboxing:** The bundled `pulsehud.service` enables `NoNewPrivileges=true`, `PrivateTmp=true`, `ProtectSystem=strict`, `MemoryMax=128M`, and `CPUQuota=15%`.

## Supported Versions

Only the latest release / `main` branch receives security updates.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.
Instead, report them privately via GitHub Security Advisories (**Security → Advisories → Report a vulnerability**) on this repository. Include reproduction steps and affected compositor/kernel details if relevant.
