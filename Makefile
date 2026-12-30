.PHONY: build test verify app release-bins install-local clean verify-live-mobile

CARGO ?= cargo
GO ?= go

build:
	$(CARGO) build --manifest-path native/Cargo.toml -p wb-server
	cd apps/desktop && $(GO) build ./...

test: build
	$(CARGO) test --manifest-path native/Cargo.toml --workspace
	cd tools/uivet && $(GO) run . "$(CURDIR)/apps/desktop"
	cd apps/desktop && $(GO) vet ./... && WB_SERVER_BIN="$(CURDIR)/native/target/debug/wb-server" $(GO) test -race -count=1 ./...
	python3 clients/tern-plugin/scripts/verify.py --mode smoke

verify:
	bash scripts/verify.sh

verify-live-mobile:
	bash scripts/verify-live-mobile.sh

app:
	bash apps/desktop/scripts/build-app.sh

release-bins:
	$(CARGO) build --release --manifest-path native/Cargo.toml -p wb-server

install-local:
	bash scripts/install-local.sh

clean:
	$(CARGO) clean --manifest-path native/Cargo.toml
	rm -rf dist/mygo-desktop
