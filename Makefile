.PHONY: check check-all clippy doc test publish-dry-run clean cli-help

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
	cargo test --workspace --lib --all-features --no-fail-fast

publish-dry-run:
	bash scripts/publish.sh --dry-run

clean:
	cargo clean
	rm -rf target/ /tmp/syathir-target

cli-help:
	cargo run -p syathir-cli -- --help
