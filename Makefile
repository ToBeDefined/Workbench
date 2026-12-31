.PHONY: build test fmt fmt-check lint verify app release-bins install-local clean verify-live-mobile demo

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

lint:
	$(CARGO) clippy --manifest-path native/Cargo.toml --workspace --all-targets -- -D warnings
	cd apps/desktop && $(CARGO) clippy --workspace --all-targets -- -D warnings

test: build
	bash scripts/architecture-guard.sh
	$(CARGO) test --manifest-path native/Cargo.toml --workspace
	cd apps/desktop && WORKSTATION_SERVER_BIN="$(CURDIR)/native/target/debug/workstation-server" $(CARGO) test --workspace -- --test-threads=1
	python3 clients/tern-plugin/scripts/verify.py --mode smoke

verify:
	bash scripts/verify.sh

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
