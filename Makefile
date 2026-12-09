# Build and test connectors. Connectors are Rust, built for
# wasm32-unknown-unknown (no WASI) and run by the plugin host in ../wayfold.
WAYFOLD ?= ../wayfold/host/bin/wayfold

.PHONY: wayfold catalog catalog-check neon neon-test neon-check neon-bench

wayfold:
	cd ../wayfold/host && go build -o bin/wayfold ./cmd/wayfold

# CONNECTORS.md: the table of every connector, from the manifests.
catalog: wayfold
	$(WAYFOLD) connector catalog .

catalog-check: wayfold
	$(WAYFOLD) connector catalog . --check

neon:
	mkdir -p neon/build
	cargo build -p neon --release --target wasm32-unknown-unknown
	cp target/wasm32-unknown-unknown/release/neon.wasm neon/build/neon.wasm

# Native tests: no WebAssembly, about a second.
neon-test:
	cargo test -p neon

# The plugin through the host: the lifecycle fixture, replayed.
neon-check: wayfold neon
	$(WAYFOLD) connector test neon --wasm neon/build/neon.wasm --wasi=false

# Start time, memory and a 10,000-account listing.
neon-bench: neon-check
	cargo run -q -p neon --example benchfixture -- neon/build/bench-10k.json
	$(WAYFOLD) connector bench neon --wasm neon/build/neon.wasm --wasi=false --fixture neon/build/bench-10k.json --runs 20
