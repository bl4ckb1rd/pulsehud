# Contributing to PulseHUD

Contributions are welcome!

## Development Workflow

```bash
# Enable local pre-commit checks (fmt + clippy + test)
git config core.hooksPath .githooks

# Format code
cargo fmt

# Lint (must pass with zero warnings)
cargo clippy --all-targets -- -D warnings

# Build release binary
cargo build --release

# Inspect detected sensors on your machine
./target/release/pulsehud --dump-sensors

# Render a headless preview PNG without attaching to Wayland
./target/release/pulsehud --render-png /tmp/pulsehud-preview.png

# Security audits (optional local tools)
cargo audit
cargo deny check
cargo geiger

# Fuzz parsers (requires nightly + cargo-fuzz)
cargo +nightly fuzz run fuzz_parsers -- -max_total_time=60
```

## Guidelines

- Keep PulseHUD **pure Rust** with no GTK/Qt runtime dependencies.
- Avoid spawning external shells/commands for telemetry; prefer direct `/proc` and `/sys` readers.
- Keep `unsafe` usage minimal and strictly justified.
- Ensure `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass before opening a PR.
- All contributions are licensed under **GPL-3.0-or-later** (see [LICENSE](LICENSE)).
