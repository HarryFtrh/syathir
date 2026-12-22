> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](LICENSE)**.

# Security Policy & Architecture

## Supported Versions

| Version | Supported |
| :--- | :---: |
| `3.0.x` | Yes |
| `2.x` | No |

## Reporting a Vulnerability

Please **do not** open public GitHub issues for suspected security vulnerabilities.

Instead, report vulnerabilities privately via GitHub Security Advisories (`Security` -> `Report a vulnerability` on the [Syathir repository](https://github.com/HarryFtrh/syathir/security/advisories)) with:
1. Affected crate(s) and version(s)
2. Minimal reproduction steps or proof-of-concept
3. Impact assessment and suggested remediation (if any)

We aim to acknowledge reports within **48 hours** and publish a coordinated fix + advisory once verified.

---

## Defense-in-Depth Security Guarantees

Syathir enforces strict compile-time and runtime protections out of the box:

1. **100% Memory-Safe Workspace (`#![forbid(unsafe_code)]`)**
   - Every single one of Syathir's 9 crates enforces `unsafe_code = "forbid"` at the workspace lint level and crate root. Zero raw pointer dereferences or manual `unsafe` blocks exist in framework code.
2. **Pre-Auth Payload Limits & Bomb Mitigation**
   - `App` enforces `axum::extract::DefaultBodyLimit` (default 10 MiB, configurable via `with_body_limit` / `APP_BODY_LIMIT_BYTES`) prior to JSON parsing or authentication handlers, preventing memory exhaustion and pre-auth decompression/JSON bombs.
3. **SSRF DNS-Pinning & Redirect Protection**
   - Outbound HTTP clients (`HttpClient`, `HttpWebhookChannel`, `OAuth`) resolve and pin DNS via `syathir_core::proxy::resolve_safe_host`, blocking private/loopback/link-local IPs, `%`-encoded host bypasses, DNS rebinding, and unsafe redirects.
4. **Constant-Time Cryptographic Verification**
   - Signed URLs, temporary storage download/upload URLs, CSRF tokens, bearer tokens, and webhook verifiers (Standard Webhooks, Stripe, GitHub, generic HMAC-SHA256 & SHA-512) use constant-time byte comparisons (`hmac::Mac::verify_slice` / `syathir_core::proxy::constant_time_eq_bytes`) to prevent timing side-channels.
5. **Password Hashing, OAuth2 PKCE & Authenticated Secret Encryption**
   - Passwords are hashed with **Argon2id** (`syathir-auth`), OAuth2 uses PKCE (`S256`) with strict `email_verified` verification, TOTP secrets are encrypted at rest with **AES-256-GCM** (`DomainKeyRing`), and `.env` files encrypted via `syathir env encrypt` use authenticated **AES-256-GCM** with per-file random salt and **Argon2id** key derivation.
6. **Storage Path Traversal & Windows NTFS 8.3 Alias Protection**
   - `syathir::storage` (`syathir-services`) strictly rejects null bytes (`\0`), parent directory traversal (`..`), absolute paths, and Windows 8.3 short-name alias patterns (`~`, such as `env~1` or `git~1`) across all storage drivers.
7. **XSS & Server-Side Template Injection (SSTI) Immunity**
   - `ViewEngine` HTML-escapes `{{ key }}` expressions by default and evaluates variables in a single non-recursive pass per scope so untrusted user strings containing `{{ ... }}` or `@if(...)` are never re-evaluated as template code.
8. **Fail-Closed Multi-Tenant PostgreSQL Row Level Security (RLS) & RBAC**
   - Schema DSL `@tenant` and `@scope(...)` models generate `FORCE ROW LEVEL SECURITY` policies using `NULLIF(current_setting(...), '')` so missing tenant context fails closed (zero rows visible), and `RbacPolicy::allows` fails closed on empty or malformed permission specs.
9. **Automated Supply-Chain & RustSec Auditing**
   - Continuous integration runs `rustsec/audit-check` against `Cargo.lock` on every push and pull request alongside `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
