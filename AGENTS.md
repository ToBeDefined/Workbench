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
- `scripts/` — Offline verification (`verify.sh`), architecture guards (`architecture-guard.sh`), workflow linter (`lint-workflows.sh`), desktop purity checks (`desktop-purity-check.sh`), demo launcher (`run-demo.sh`), mobile verification (`verify-live-mobile.sh`), and local installer (`install-local.sh`).
- `.githooks/` — Versioned native Git hooks (`pre-commit`).
- `docs/`, `evals/`, `plan/` — Architecture/design docs, benchmark fixtures, and archived plans.

The repository root and both Rust workspaces pin `channel = "stable"`, `profile = "minimal"`, and `components = ["rustfmt", "clippy"]` in `rust-toolchain.toml`, `native/rust-toolchain.toml`, and `apps/desktop/rust-toolchain.toml`.

## Prerequisites & Zero-Node Rule

- Production builds, hooks, and verification require **no Node.js, npm, or third-party hook managers**.
- Required tools: Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy`), `bash`, `python3`, `git`, `make`.
- Optional tools: `shellcheck` (automatically used by `make lint`, `.githooks/pre-commit`, and `actionlint` when present in `PATH`), `actionlint` (automatically used by `scripts/lint-workflows.sh`, `make lint`, `make preflight`, and `.githooks/pre-commit` when present in `PATH`; required in CI `preflight`), `luau-lsp`, and Tern binary (for Luau plugin verification on macOS).

## First-Time Setup: Git Hooks

Install the versioned pre-commit hook once after cloning:

```bash
make install-hooks
```

This ensures `.githooks/pre-commit` is executable and configures `git config core.hooksPath .githooks`.

On `git commit`, `.githooks/pre-commit` inspects **only staged files** and fails fast on any error:

- Staged `native/**/*.rs` -> `cargo fmt --manifest-path native/Cargo.toml --all -- --check`, `cargo clippy --manifest-path native/Cargo.toml --workspace --all-targets -- -D warnings`, and `bash scripts/architecture-guard.sh`
- Staged `apps/desktop/**/*.rs` -> `cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check`, `cargo clippy --manifest-path apps/desktop/Cargo.toml --workspace --all-targets -- -D warnings`, and `bash scripts/architecture-guard.sh`
- Staged `Cargo.toml` / `Cargo.lock` / `scripts/architecture-guard.sh` -> `bash scripts/architecture-guard.sh`
- Staged `design-system/*` or `clients/tern-plugin/tokens.css` -> `python3 design-system/sync_tokens.py --check`
- Staged `*.sh` (and `.githooks/pre-commit`) -> `bash -n` and `shellcheck` (when present in `PATH`)
- Staged `*.py` -> `python3 -m py_compile`
- Staged `.github/workflows/*.yml`, `.github/workflows/*.yaml`, or `scripts/lint-workflows.sh` -> `bash scripts/lint-workflows.sh` (offline 40-char commit SHA-pinning check + `actionlint` when present in `PATH`)

## Fast Local Checks & Common Make Targets

Run these before committing or opening a pull request:

```bash
make fmt            # Format both Rust workspaces (native/ and apps/desktop/)
make fmt-check      # Check Rust formatting without modifying files (matches CI)
make lint           # Check formatting, run clippy (-D warnings), syntax-check all .sh/.py scripts, and lint .github/workflows/ (SHA-pinning + optional actionlint)
make preflight      # Fast local preflight (fmt-check, workflow linting, architecture guards, Linux-compatible clippy -D warnings, 9 platform-independent crate test suites, and workstation-server gitops unit tests)
make test           # Build + architecture guards + workspace tests + Tern plugin smoke
make verify         # Run full 8-stage offline verification suite (scripts/verify.sh; check-only schema diff)
make update-schemas # Refresh contracts/workstation-server-schemas.json via scripts/verify.sh --update-schemas
make e2e            # Run macOS AppKit headless E2E gallery suite (requires pinned nsh CLI)
make coverage       # Run cargo-llvm-cov summary on pure core crates (requires cargo-llvm-cov)
```

Additional verification flags on `scripts/verify.sh`:

```bash
bash scripts/verify.sh --ci              # Headless CI parity (stages 1-7 + CI-safe Stage 8 Tern static check; debug .app bundle)
bash scripts/verify.sh --ci --release-app # Headless CI parity with full release .app bundle (used on main pushes)
bash scripts/verify.sh --debug-app       # Fast Stage 6 debug .app bundle + --self-test
bash scripts/verify.sh --skip-tern       # Skip Stage 8 Tern verification completely
bash scripts/verify.sh --update-schemas  # Write updated RPC schemas to contracts/workstation-server-schemas.json
```

By default, `scripts/verify.sh` verifies `contracts/workstation-server-schemas.json` in read-only mode (exporting to a temporary file and failing on `diff -u` if drifted) without mutating the tracked schema file. Run `make update-schemas` (or `bash scripts/verify.sh --update-schemas`, optionally with `--skip-tern` / `--ci`) after intentional `workstation-server` RPC schema changes, then re-verify with `make verify` or `bash scripts/verify.sh --ci`.

Other useful targets:

```bash
make build          # Build workstation-server and apps/desktop
make app            # Package dist/desktop/Workstation.app (macOS)
make install-hooks  # Configure git core.hooksPath to .githooks
```

## Local CI Parity (`.github/workflows/ci.yml`)

`.github/workflows/ci.yml` (`native-ci`) runs four jobs:

- `changes` (`ubuntu-latest`): inspects changed paths on `pull_request` via `git diff --name-only` (and outputs `code=true` on `push` and `workflow_dispatch`). Pull requests touching only `docs/**`, `plan/**`, or `**/*.md` take the docs-only fast path (`code=false`), skipping `preflight` and `native-and-desktop`.
- `preflight` (`ubuntu-latest`): fast-fail Linux pre-flight checks (runs only when `changes.outputs.code == 'true'`).
- `native-and-desktop` (`macos-26`): full macOS verification (runs after `preflight` only when `changes.outputs.code == 'true'`).
- `ci-gate` (`ubuntu-latest`, displayed as **`CI gate`**): always-run gate job (`if: always()`) that reports `success` on docs-only pull requests and requires both `preflight` and `native-and-desktop` to succeed on code changes. Configure **`CI gate`** as the required status check in GitHub branch protection rules or rulesets on `main`.

The `preflight` and `native-and-desktop` jobs map directly to the local commands below:

```bash
# 1. Fetch Cargo dependencies so offline cargo tree guards work on clean checkouts
cargo fetch --manifest-path native/Cargo.toml --locked
cargo fetch --manifest-path apps/desktop/Cargo.toml --locked

# 2. Fast pre-flight checks (matches Linux preflight job: fmt-check, workflow linting via
#    scripts/lint-workflows.sh [run with --strict in CI], architecture guards,
#    clippy --all-targets --locked -D warnings on native/ workspace + workstation-desktop-core
#    + workstation-ui-kit, cargo test --locked across the 7 non-server native crates
#    + workstation-desktop-core + workstation-ui-kit, and workstation-server check + gitops unit tests)
make preflight

# 3. Full headless offline CI verification (stages 1-8: architecture guards,
#    native + desktop fmt/clippy --all-targets --locked -D warnings, native build/tests,
#    desktop purity gates/tests, Workstation.app bundle + --self-test, CLI smoke + schema diff,
#    and CI-safe Tern manifest/script static checks)
bash scripts/verify.sh --ci
```

## Guardrails for Coding Agents

- Run `make fmt` and `make lint` before pushing changes, and run the CI parity commands above for every workspace you touch.
- Do **not** silence real Clippy defects (such as `clippy::never_loop` or `clippy::await_holding_lock`) with `#[allow(...)]` attributes or global lint disables.
- Do **not** skip hooks (`--no-verify`) or weaken checks in `.githooks/pre-commit`, `scripts/verify.sh`, `scripts/architecture-guard.sh`, or `.github/workflows/ci.yml`.
- Preserve clean-architecture boundaries enforced by `scripts/architecture-guard.sh` (pure domain/application/desktop-core crates, thin RPC arms, zero WebView/QuickJS in desktop).
- Follow the `Workstation` naming convention documented at the top of `README.md`.
