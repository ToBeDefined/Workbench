# AGENTS.md

Guidance for contributors and coding agents working in the **Workstation** repository.

## Repository Layout

- `native/` — Core Rust workspace (`native/Cargo.toml`, edition 2024):
  - `crates/workstation-domain/` — Pure domain models, workflow specs, and MVI reducers (zero IO, zero SQLite, zero NSH).
  - `crates/workstation-protocol/` — RPC contract DTOs, JSON schemas, and error types.
  - `crates/workstation-application/` — Application services and port abstractions.
  - `crates/workstation-infrastructure/` — SQLite persistence, git worktree/pool management, and external port implementations.
  - `crates/workstation-server/` — Daemon server (`workstation-server`), CLI (`workstation`), and native bridge (`workstation-stdio-bridge`).
  - `crates/cmd-guard/` — Shell command static risk analyzer (`workstation-cmd-guard`).
  - `crates/tree-hash/` — Git tree OID calculation (`workstation-tree-hash`).
  - `crates/log-digest/` — Streaming log root-cause fingerprinting (`workstation-log-digest`).
- `apps/desktop/` — Pure Rust NSH native macOS desktop app workspace (`apps/desktop/Cargo.toml`, edition 2024, zero WebView, zero QuickJS):
  - `crates/workstation-desktop-core/` — Pure MVI reducer and state mapping core (no UI framework dependencies).
  - `scripts/` — `build-app.sh`, `setup-nsh-cli.sh`, `verify-e2e.sh`, `demo_fixture.py`.
- `clients/tern-plugin/` — Tern Luau plugin and verification runner (`scripts/verify.py`).
- `contracts/` — Exported RPC JSON schemas (`workstation-server-schemas.json`).
- `scripts/` — Offline verification (`verify.sh`), architecture guards (`architecture-guard.sh`), demo launcher (`run-demo.sh`), mobile verification (`verify-live-mobile.sh`), and local installer (`install-local.sh`).
- `.githooks/` — Versioned native Git hooks (`pre-commit`).
- `docs/`, `evals/`, `plan/` — Architecture/design docs, benchmark fixtures, and archived plans.

Both Rust workspaces pin `channel = "stable"`, `profile = "minimal"`, and `components = ["rustfmt", "clippy"]` in their respective `rust-toolchain.toml` files (`native/rust-toolchain.toml` and `apps/desktop/rust-toolchain.toml`).

## Prerequisites & Zero-Node Rule

- Production builds, hooks, and verification require **no Node.js, npm, or third-party hook managers**.
- Required tools: Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy`), `bash`, `python3`, `git`, `make`.
- Optional tools: `shellcheck` (automatically used by `make lint` and `.githooks/pre-commit` when present in `PATH`), `luau-lsp`, and Tern binary (for Luau plugin verification on macOS).

## First-Time Setup: Git Hooks

Install the versioned pre-commit hook once after cloning:

```bash
make install-hooks
```

This ensures `.githooks/pre-commit` is executable and configures `git config core.hooksPath .githooks`.

On `git commit`, `.githooks/pre-commit` inspects **only staged files** and fails fast on any error:

- Staged `native/**/*.rs` -> `cargo fmt --manifest-path native/Cargo.toml --all -- --check` and `cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets -- -D warnings`
- Staged `apps/desktop/**/*.rs` -> `cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check` and `cargo clippy --manifest-path apps/desktop/Cargo.toml --workspace --all-targets -- -D warnings`
- Staged `*.sh` (and `.githooks/pre-commit`) -> `bash -n` and `shellcheck` (when present in `PATH`)
- Staged `*.py` -> `python3 -m py_compile`

## Fast Local Checks & Common Make Targets

Run these before committing or opening a pull request:

```bash
make fmt            # Format both Rust workspaces (native/ and apps/desktop/)
make fmt-check      # Check Rust formatting without modifying files (matches CI)
make lint           # Check formatting, run clippy (-D warnings), and syntax-check all .sh/.py scripts
make test           # Build + architecture guards + workspace tests + Tern plugin smoke
make verify         # Run full offline verification suite (scripts/verify.sh)
```

Other useful targets:

```bash
make build          # Build workstation-server and apps/desktop
make app            # Package dist/desktop/Workstation.app (macOS)
make install-hooks  # Configure git core.hooksPath to .githooks
```

## Local CI Parity (`.github/workflows/ci.yml`)

Every job in `.github/workflows/ci.yml` (`native-ci`, running on `macos-15`) maps directly to the local commands below.

### Job 1: `rust-server-and-native`

```bash
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo test --manifest-path native/Cargo.toml --workspace --locked
cargo build --manifest-path native/Cargo.toml -p workstation-server --bins --locked
```

### Job 2: `nsh-desktop-app`

```bash
# 1. Check formatting and lint desktop workspace
(
  cd apps/desktop
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets --locked -- -D warnings
)

# 2. Check zero QuickJS / nsh-js in normal dependencies and run desktop workspace tests
(
  cd apps/desktop
  cargo tree --locked --edges normal | (! grep -qiE 'quickjs|nsh-js')
  WORKSTATION_SERVER_BIN="$PWD/../../native/target/debug/workstation-server" cargo test --workspace --locked -- --test-threads=1
)

# 3. Run architecture & layering guards
bash scripts/architecture-guard.sh

# 4. Build Workstation.app bundle (macOS)
bash apps/desktop/scripts/build-app.sh
```

## Guardrails for Coding Agents

- Run `make fmt` and `make lint` before pushing changes, and run the CI parity commands above for every workspace you touch.
- Do **not** silence real Clippy defects (such as `clippy::never_loop` or `clippy::await_holding_lock`) with `#[allow(...)]` attributes or global lint disables.
- Do **not** skip hooks (`--no-verify`) or weaken checks in `.githooks/pre-commit`, `scripts/verify.sh`, `scripts/architecture-guard.sh`, or `.github/workflows/ci.yml`.
- Preserve clean-architecture boundaries enforced by `scripts/architecture-guard.sh` (pure domain/application/desktop-core crates, thin RPC arms, zero WebView/QuickJS in desktop).
- Follow the `Workstation` naming convention documented at the top of `README.md`.
