# Build and test connectors. During the ADR 0024 spike, Neon is built three
# ways: standard Go and TinyGo (0.45.0 or later) from the same Go source, and
# Rust for wasm32-unknown-unknown (no WASI).
WAYFOLD ?= ../wayfold/host/bin/wayfold

.PHONY: neon-go neon-tinygo neon-rust neon-test neon-check neon-bench wayfold

wayfold:
	cd ../wayfold/host && go build -o bin/wayfold ./cmd/wayfold

neon-go:
	cd neon/go && GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -trimpath -ldflags='-s -w' -o ../build/neon-go.wasm .

neon-tinygo:
	cd neon/go && tinygo build -target wasip1 -buildmode=c-shared -no-debug -o ../build/neon-tinygo.wasm .

neon-rust:
	cargo build -p neon --release --target wasm32-unknown-unknown
	cp target/wasm32-unknown-unknown/release/neon.wasm neon/build/neon-rust.wasm

# Native tests in both languages: no WebAssembly, about a second each.
neon-test:
	cd neon/go && go test ./...
	cargo test -p neon

# Both builds through the plugin host: the lifecycle fixture, replayed.
neon-check: wayfold neon-go neon-tinygo neon-rust
	$(WAYFOLD) connector test neon --wasm neon/build/neon-go.wasm
	$(WAYFOLD) connector test neon --wasm neon/build/neon-tinygo.wasm
	$(WAYFOLD) connector test neon --wasm neon/build/neon-rust.wasm --wasi=false

# Start time, memory and a 10,000-account listing for both builds.
neon-bench: neon-check
	cd neon/go && go run ./benchfixture ../build/bench-10k.json
	$(WAYFOLD) connector bench neon --wasm neon/build/neon-go.wasm --fixture neon/build/bench-10k.json --runs 20
	$(WAYFOLD) connector bench neon --wasm neon/build/neon-tinygo.wasm --fixture neon/build/bench-10k.json --runs 20
	$(WAYFOLD) connector bench neon --wasm neon/build/neon-rust.wasm --wasi=false --fixture neon/build/bench-10k.json --runs 20
