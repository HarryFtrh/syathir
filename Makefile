.PHONY: check check-all clippy doc test publish-dry-run install-kiri dev-up dev-down dev-logs clean cli-help

# Prefer Kiri (`libracoder/kiri` Rust container runtime) when installed, falling back to Docker
CONTAINER_COMPOSE := $(shell if command -v kiri >/dev/null 2>&1; then echo "kiri compose"; else echo "docker compose"; fi)

check:
	cargo check --workspace --all-targets

check-all:
	cargo check --workspace --all-targets --all-features

clippy:
	cargo clippy --workspace --all-targets --all-features -- -D warnings

doc:
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features

test:
	cargo test --workspace --no-fail-fast

publish-dry-run:
	bash scripts/publish.sh --dry-run

install-kiri:
	bash scripts/install-kiri.sh

dev-up:
	$(CONTAINER_COMPOSE) -f examples/sample_app/docker-compose.dev.yml up -d

dev-down:
	$(CONTAINER_COMPOSE) -f examples/sample_app/docker-compose.dev.yml down

dev-logs:
	$(CONTAINER_COMPOSE) -f examples/sample_app/docker-compose.dev.yml logs -f

clean:
	cargo clean
	rm -rf target/ /tmp/syathir-target

cli-help:
	cargo run -p syathir-cli -- --help
