.PHONY: build test fmt fmt-check lint preflight verify update-schemas app release-bins install-local clean verify-live-mobile e2e coverage audit demo install-hooks

CARGO ?= cargo

build:
	$(CARGO) build --manifest-path native/Cargo.toml -p workstation-server
	$(CARGO) build --manifest-path apps/desktop/Cargo.toml

fmt:
	$(CARGO) fmt --manifest-path native/Cargo.toml --all
	$(CARGO) fmt --manifest-path apps/desktop/Cargo.toml --all

fmt-check:
	$(CARGO) fmt --manifest-path native/Cargo.toml --all -- --check
	$(CARGO) fmt --manifest-path apps/desktop/Cargo.toml --all -- --check

lint: fmt-check
	$(CARGO) clippy --manifest-path native/Cargo.toml --workspace --all-targets -- -D warnings
	$(CARGO) clippy --manifest-path apps/desktop/Cargo.toml --workspace --all-targets -- -D warnings
	@bash -euo pipefail -c ' \
		sh_files=(".githooks/pre-commit"); \
		while IFS= read -r -d "" f; do sh_files+=("$$f"); done < <(git ls-files -z "*.sh"); \
		for f in "$${sh_files[@]}"; do \
			bash -n "$$f"; \
			if command -v shellcheck >/dev/null 2>&1; then \
				shellcheck "$$f"; \
			fi; \
		done; \
		pycache_dir="$$(mktemp -d)"; \
		trap "rm -rf \"$$pycache_dir\"" EXIT; \
		py_files=(); \
		while IFS= read -r -d "" f; do \
			py_files+=("$$f"); \
			PYTHONPYCACHEPREFIX="$$pycache_dir" python3 -m py_compile "$$f"; \
		done < <(git ls-files -z "*.py"); \
		if [ "$${#py_files[@]}" -gt 0 ] && command -v ruff >/dev/null 2>&1; then \
			ruff check "$${py_files[@]}"; \
		fi \
	'
	bash scripts/lint-workflows.sh

install-hooks:
	chmod +x .githooks/pre-commit
	git config core.hooksPath .githooks
	@echo "Git hooks installed (core.hooksPath=.githooks)"

test: build
	bash scripts/architecture-guard.sh
	$(CARGO) test --manifest-path native/Cargo.toml --workspace
	cd apps/desktop && WORKSTATION_SERVER_BIN="$(CURDIR)/native/target/debug/workstation-server" $(CARGO) test --workspace -- --test-threads=1
	@bash -euo pipefail -c ' \
		shopt -s nullglob; \
		specs=(clients/tern-plugin/tests/*_spec.luau); \
		if [ "$${#specs[@]}" -eq 0 ]; then \
			echo "FAIL: no Tern Luau unit specs found matching clients/tern-plugin/tests/*_spec.luau" >&2; \
			exit 1; \
		fi; \
		while IFS= read -r spec_path; do \
			spec_rel="$${spec_path#clients/tern-plugin/}"; \
			python3 clients/tern-plugin/scripts/verify.py --unit-headless "$$spec_rel"; \
		done < <(printf "%s\n" "$${specs[@]}" | LC_ALL=C sort); \
		python3 clients/tern-plugin/scripts/verify.py --mode typecheck; \
		if [ -n "$${WORKSTATION_TERN_BIN:-}" ] && [ -x "$${WORKSTATION_TERN_BIN}" ] || [ -x "/Applications/Tern.app/Contents/MacOS/tern" ] || command -v tern >/dev/null 2>&1; then \
			python3 clients/tern-plugin/scripts/verify.py --mode smoke; \
		else \
			echo "Note: Tern.app not installed; skipped GUI smoke check (headless Luau specs + typecheck passed)"; \
		fi \
	'

preflight: fmt-check
	bash scripts/lint-workflows.sh
	bash scripts/architecture-guard.sh
	bash scripts/desktop-purity-check.sh deps --manifest-path apps/desktop/Cargo.toml --locked
	bash scripts/desktop-purity-check.sh source
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/tern-manifest-check.py
	$(CARGO) clippy --manifest-path native/Cargo.toml --workspace --all-targets --locked -- -D warnings
	$(CARGO) clippy --manifest-path apps/desktop/Cargo.toml -p workstation-desktop-core -p workstation-ui-kit --all-targets --locked -- -D warnings
	$(CARGO) test --manifest-path native/Cargo.toml -p workstation-domain -p workstation-protocol -p workstation-application -p workstation-infrastructure -p workstation-cmd-guard -p workstation-tree-hash -p workstation-log-digest --locked
	$(CARGO) test --manifest-path apps/desktop/Cargo.toml -p workstation-desktop-core -p workstation-ui-kit --locked
	$(CARGO) check --manifest-path native/Cargo.toml -p workstation-server --all-targets --locked
	$(CARGO) test --manifest-path native/Cargo.toml -p workstation-server --lib gitops --locked

verify:
	bash scripts/verify.sh

e2e:
	bash apps/desktop/scripts/verify-e2e.sh

coverage:
	@if ! $(CARGO) llvm-cov --version >/dev/null 2>&1; then \
		echo "cargo-llvm-cov not installed. Install via: cargo install cargo-llvm-cov" >&2; \
		exit 1; \
	fi
	$(CARGO) llvm-cov --manifest-path native/Cargo.toml -p workstation-domain -p workstation-protocol -p workstation-application -p workstation-cmd-guard -p workstation-tree-hash -p workstation-log-digest --summary-only
	$(CARGO) llvm-cov --manifest-path apps/desktop/Cargo.toml -p workstation-desktop-core --summary-only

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
	$(CARGO) build --release --manifest-path native/Cargo.toml -p workstation-server

install-local:
	bash scripts/install-local.sh

clean:
	$(CARGO) clean --manifest-path native/Cargo.toml
	$(CARGO) clean --manifest-path apps/desktop/Cargo.toml
	rm -rf dist/desktop
