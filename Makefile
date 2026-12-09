# Build and test connectors. During the ADR 0024 spike, Neon is built two
# ways from the same Go source: standard Go and TinyGo (0.45.0 or later).
WAYFOLD ?= ../wayfold/host/bin/wayfold

.PHONY: neon-go neon-tinygo neon-test neon-check neon-bench wayfold

wayfold:
	cd ../wayfold/host && go build -o bin/wayfold ./cmd/wayfold

neon-go:
	cd neon/go && GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -trimpath -ldflags='-s -w' -o ../build/neon-go.wasm .

neon-tinygo:
	cd neon/go && tinygo build -target wasip1 -buildmode=c-shared -no-debug -o ../build/neon-tinygo.wasm .

# Native Go tests: no WebAssembly, runs in under a second.
neon-test:
	cd neon/go && go test ./...

# Both builds through the plugin host: the lifecycle fixture, replayed.
neon-check: wayfold neon-go neon-tinygo
	$(WAYFOLD) connector test neon --wasm neon/build/neon-go.wasm
	$(WAYFOLD) connector test neon --wasm neon/build/neon-tinygo.wasm

# Start time, memory and a 10,000-account listing for both builds.
neon-bench: neon-check
	cd neon/go && go run ./benchfixture ../build/bench-10k.json
	$(WAYFOLD) connector bench neon --wasm neon/build/neon-go.wasm --fixture neon/build/bench-10k.json --runs 20
	$(WAYFOLD) connector bench neon --wasm neon/build/neon-tinygo.wasm --fixture neon/build/bench-10k.json --runs 20
