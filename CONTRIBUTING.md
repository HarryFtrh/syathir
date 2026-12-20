> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](LICENSE)**.

# Contributing to Syathir

Thank you for contributing to **Syathir**! This guide covers workspace setup, engineering invariants, testing, and release procedures.

---

## Prerequisites

- **Rust**: Stable toolchain `1.85+` (`rustfmt` and `clippy` components installed)
- **Fast Linker (Linux)**: `mold` (`sudo apt install mold`, configured in `.cargo/config.toml`)
- **Optional External Services** (for integration testing cloud drivers): PostgreSQL, Redis, MinIO, Meilisearch (available via `make dev-up`)

## Common Commands

```bash
# Type-check workspace with default features
make check

# Type-check workspace with all features & external cloud drivers
make check-all

# Run strict Clippy lints (zero warnings allowed)
make clippy

# Build Rustdoc documentation with warnings denied
make doc

# Run workspace unit and integration test suites
make test

# Verify crates.io topological packaging dry-run
make publish-dry-run
```

---

## Non-Negotiable Engineering Standards

1. **Zero `unsafe` Code (`#![forbid(unsafe_code)]`)**
   - Every crate in `crates/*` must retain `#![forbid(unsafe_code)]` (or `[lints] workspace = true`). PRs introducing `unsafe` blocks will not be merged.
2. **Zero Compiler & Clippy Warnings**
   - All targets (library, binaries, tests, examples) must pass `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
3. **Strict Modular Boundaries**
   - Lower-level crates (`syathir-core`, `syathir-macros`) must remain lightweight and free of HTTP/ORM cyclic dependencies.
   - Heavy external SDKs (`rust-s3`, `lettre`, `redis`, `reqwest`) must remain feature-gated behind opt-in Cargo features so default and `api-slim` compile times stay fast.
4. **Tests & Fakes**
   - Every new subsystem feature should include deterministic unit tests using in-memory drivers or `*Fake` test doubles (`MemoryQueue`, `MemoryDisk`, `CacheFake`, `EventFake`, `FeatureFake`, `SearchFake`, `HttpFake`, `OtlpSpanBuffer`).

---

## Publishing a New Release

Because the 8 crates in `crates/*` form a directed acyclic dependency graph, publishing to `crates.io` **must** follow topological order:

```bash
# 1. Dry-run verification
bash scripts/publish.sh --dry-run

# 2. Live publish to crates.io (requires CARGO_REGISTRY_TOKEN or `cargo login`)
bash scripts/publish.sh

# 3. Resume from a specific crate if interrupted
bash scripts/publish.sh --from syathir-http
```

Pushing a version tag matching `v*.*.*` (for example `git tag -a v3.0.0 -m "Release v3.0.0" && git push origin v3.0.0`) triggers `.github/workflows/release.yml` to build and attach precompiled `syathir` CLI binaries for Linux, macOS, and Windows.
