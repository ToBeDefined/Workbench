.PHONY: build test fmt fmt-check lint-scripts lint preflight verify update-schemas app release-bins install-local clean verify-live-mobile e2e coverage audit demo install-hooks

CARGO ?= cargo

build:
	$(CARGO) build --manifest-path native/Cargo.toml -p workstation-server --locked
	$(CARGO) build --manifest-path apps/desktop/Cargo.toml --locked

fmt:
	$(CARGO) fmt --manifest-path native/Cargo.toml --all
	$(CARGO) fmt --manifest-path apps/desktop/Cargo.toml --all

fmt-check:
	$(CARGO) fmt --manifest-path native/Cargo.toml --all -- --check
	$(CARGO) fmt --manifest-path apps/desktop/Cargo.toml --all -- --check

lint-scripts:
	bash scripts/lint-scripts.sh

lint: fmt-check lint-scripts
	$(CARGO) clippy --manifest-path native/Cargo.toml --workspace --all-targets --locked -- -D warnings
	$(CARGO) clippy --manifest-path apps/desktop/Cargo.toml --workspace --all-targets --locked -- -D warnings
	bash scripts/lint-workflows.sh

install-hooks:
	chmod +x .githooks/pre-commit
	git config core.hooksPath .githooks
	@echo "Git hooks installed (core.hooksPath=.githooks)"

test: build
	bash scripts/architecture-guard.sh
	$(CARGO) test --manifest-path native/Cargo.toml --workspace --locked
	cd apps/desktop && WORKSTATION_SERVER_BIN="$(CURDIR)/native/target/debug/workstation-server" $(CARGO) test --workspace --locked -- --test-threads=1
	bash scripts/check-tern-luau.sh
	@bash -euo pipefail -c ' \
		if [ -n "$${WORKSTATION_TERN_BIN:-}" ] && [ -x "$${WORKSTATION_TERN_BIN}" ] || [ -x "/Applications/Tern.app/Contents/MacOS/tern" ] || command -v tern >/dev/null 2>&1; then \
			python3 clients/tern-plugin/scripts/verify.py --mode smoke; \
		else \
			echo "Note: Tern.app not installed; skipped GUI smoke check (headless Tern Luau check completed)"; \
		fi \
	'

preflight: fmt-check lint-scripts
	bash scripts/lint-workflows.sh
	bash apps/desktop/scripts/test-build-app.sh
	bash scripts/architecture-guard.sh
	bash scripts/desktop-purity-check.sh deps --manifest-path apps/desktop/Cargo.toml --locked
	bash scripts/desktop-purity-check.sh source
	bash scripts/check-tern-luau.sh
	$(CARGO) clippy --manifest-path native/Cargo.toml --workspace --all-targets --locked -- -D warnings
	$(CARGO) clippy --manifest-path apps/desktop/Cargo.toml -p workstation-desktop-core -p workstation-ui-kit --all-targets --locked -- -D warnings
	$(CARGO) test --manifest-path native/Cargo.toml -p workstation-domain -p workstation-protocol -p workstation-application -p workstation-infrastructure -p workstation-cmd-guard -p workstation-git-cmd -p workstation-tree-hash -p workstation-log-digest --locked
	$(CARGO) test --manifest-path apps/desktop/Cargo.toml -p workstation-desktop-core -p workstation-ui-kit --locked
	$(CARGO) check --manifest-path native/Cargo.toml -p workstation-server --all-targets --locked
	$(CARGO) test --manifest-path native/Cargo.toml -p workstation-server --lib gitops --locked

verify:
	bash scripts/verify.sh

e2e:
	bash apps/desktop/scripts/verify-e2e.sh

coverage:
	CARGO="$(CARGO)" bash scripts/coverage.sh

audit:
	@if ! $(CARGO) audit --version >/dev/null 2>&1; then \
		echo "cargo-audit not installed. Install via: cargo install --locked cargo-audit" >&2; \
		exit 1; \
	fi
	$(CARGO) audit --file native/Cargo.lock --deny yanked
	$(CARGO) audit --file apps/desktop/Cargo.lock --deny yanked

update-schemas:
	bash scripts/verify.sh --update-schemas

verify-live-mobile:
	bash scripts/verify-live-mobile.sh

app:
	bash apps/desktop/scripts/build-app.sh

demo:
	bash scripts/run-demo.sh

release-bins:
	$(CARGO) build --release --locked --manifest-path native/Cargo.toml -p workstation-server

install-local:
	bash scripts/install-local.sh

clean:
	$(CARGO) clean --manifest-path native/Cargo.toml
	$(CARGO) clean --manifest-path apps/desktop/Cargo.toml
	rm -rf dist/desktop
