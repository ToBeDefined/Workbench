# Workstation Repository Agent & Contributor Guidelines

This repository contains two Rust workspaces:

- `native/` — Rust 2021 workspace (`workstation-server`, `workstation-domain`, `workstation-protocol`, `workstation-application`, `workstation-infrastructure`, `cmd-guard`, `tree-hash`, `log-digest`).
- `apps/desktop/` — Rust 2024 workspace (`workstation-desktop` using Native Shell on macOS, plus pure-Rust `workstation-desktop-core`).

Both workspaces pin `channel = "stable"`, `profile = "minimal"`, and `components = ["rustfmt", "clippy"]` in their respective `rust-toolchain.toml` files.

## Required Local Checks Before Opening a Pull Request

GitHub Actions (`.github/workflows/ci.yml`) enforces strict `rustfmt` and `clippy` gates across both workspaces. Run the same commands locally before pushing:

### Format

```bash
# Auto-format both Rust workspaces
make fmt

# Check formatting without modifying files (matches CI)
make fmt-check
# Equivalent to:
#   cargo fmt --manifest-path native/Cargo.toml --all -- --check
#   cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check
```

### Lint (Clippy)

```bash
# Run Clippy with -D warnings across both workspaces (matches CI)
make lint
# Equivalent to:
#   cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets -- -D warnings
#   (cd apps/desktop && cargo clippy --workspace --all-targets -- -D warnings)
```

Do not silence real defects (such as `clippy::never_loop` or `clippy::await_holding_lock`) with `#[allow(...)]` attributes or global lint disables.

### Architecture Guards & Tests

```bash
# Architecture & layering guards (fast, offline)
bash scripts/architecture-guard.sh

# Native workspace tests
cargo test --manifest-path native/Cargo.toml --workspace

# Desktop workspace tests (macOS; workstation-desktop-core also runs on Linux)
cargo build --manifest-path native/Cargo.toml -p workstation-server --bins
(cd apps/desktop && WORKSTATION_SERVER_BIN="$PWD/../../native/target/debug/workstation-server" cargo test --workspace -- --test-threads=1)

# Full offline verification (architecture guards + fmt + clippy + tests + .app bundle + CLI + Tern plugin)
make verify
# Equivalent to: bash scripts/verify.sh
```
