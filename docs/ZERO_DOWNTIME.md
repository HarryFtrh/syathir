> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Anti-Downtime & Zero-Downtime Deployment Guide / Panduan Deployment Tanpa Downtime

<p align="center">
  <strong>Production deployment guide for zero-downtime rolling updates in Syathir applications running on Docker Compose and Kubernetes.</strong><br>
  <em>Panduan deployment produksi untuk pembaruan rolling update tanpa downtime pada aplikasi Syathir di Docker Compose dan Kubernetes.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. The Three Pillars of Zero-Downtime in Syathir

To execute rolling updates without dropping a single in-flight client connection or triggering HTTP 502 Bad Gateway errors, three distinct layers operate in unison:

```text
                            External Traffic (Users)
                                       │
                         ┌─────────────▼─────────────┐
                         │ Caddy / K8s Ingress Proxy │
                         └─────────────┬─────────────┘
                                       │ (Routes only to READY instances)
                        ┌──────────────┴──────────────┐
                        ▼                             ▼
             ┌─────────────────────┐       ┌─────────────────────┐
             │ Pod 1 (Old Version) │       │ Pod 2 (New Version) │
             │ Status: Terminating │       │ Status: Booting...  │
             │  - SIGTERM received │       │  - Migrations run   │
             │  - preStop: sleep 5 │       │  - /readyz -> OK!   │
             │  - Graceful drain   │       │  - Traffic switched │
             └─────────────────────┘       └─────────────────────┘
```

1. **Graceful Shutdown (Rust Kernel Layer - `syathir-http`)**:
   Upon receiving `SIGTERM` or `SIGINT` from the operating system or container runtime:
   - The Axum server stops accepting new connections immediately.
   - Ongoing in-flight requests are allowed to complete cleanly within a graceful timeout window.
   - Database connection pools and queue workers are flushed and released cleanly.
2. **Active Readiness Probing (`/readyz`)**:
   Reverse proxies (Caddy or Kubernetes Ingress) **never** direct production traffic to a newly spawned container until its database connection pool and internal readiness checks return HTTP 200 OK.
3. **Start-Before-Stop Rolling Strategy**:
   New container instances must boot and pass readiness probes **before** old instances are terminated (`maxSurge: 1, maxUnavailable: 0`).

### 2. Zero-Downtime on Kiri & Docker Compose (Multi-Proxy Support)

Syathir treats **[Kiri](https://github.com/libracoder/kiri)** as its recommended first-class container runtime replacement for Docker Desktop:
- **100% Rust Engine**: Runs containers directly on Linux/WSL2 (`/run/kiri/docker.sock`) or lightweight Apple `Virtualization.framework` on macOS without heavy `dockerd`/`containerd` overhead.
- **Drop-in Compose & `*.kiri.local` HTTPS**: Existing `compose.yml` / `docker-compose.yml` files work natively via `syathir kiri up` (`kiri compose up -d`), automatically assigning local HTTPS domains (`https://<container>.kiri.local`).
- **Built-in HTTPS Tunnel & K8s**: Share local port 8000 publicly with `syathir kiri share 8000` or spin up a local Kubernetes test cluster with `syathir kiri k8s start`.

Every newly scaffolded Syathir application provides production-grade `docker-compose.yml` templates and ready-to-run configurations under `deploy/proxies/` for all major reverse proxies:

| Proxy | Profile Directory | Health Check Mechanism | Best Use Case |
| :--- | :--- | :--- | :--- |
| **Pingora** *(Default — Cloudflare)* | `deploy/proxies/pingora/` | `HttpHealthCheck(/readyz)` | **100% Rust**, zero GC pauses, hyper-scale Cloudflare edge engine |
| **Caddy** | `deploy/proxies/caddy/` | `health_uri /readyz` (Active 3s) | Automatic HTTPS, modern Zstd compression, cleanest DX |
| **Traefik** | `deploy/proxies/traefik/` | `loadbalancer.healthcheck.path=/readyz` | Dynamic Docker label auto-discovery |
| **HAProxy** | `deploy/proxies/haproxy/` | `option httpchk GET /readyz` | Millions of concurrent connections, maximum raw L7 throughput |
| **Nginx** | `deploy/proxies/nginx/` | `proxy_next_upstream error timeout http_502` | Battle-tested enterprise legacy infrastructure |

#### Running with Your Preferred Proxy:
```bash
# Option A: Default Cloudflare Pingora (100% Rust Gateway)
docker compose up -d

# Option B: Caddy (Automatic HTTPS)
docker compose -f deploy/proxies/caddy/docker-compose.caddy.yml up -d

# Option C: Traefik
docker compose -f deploy/proxies/traefik/docker-compose.traefik.yml up -d

# Option D: HAProxy
docker compose -f deploy/proxies/haproxy/docker-compose.haproxy.yml up -d

# Option E: Nginx
docker compose -f deploy/proxies/nginx/docker-compose.nginx.yml up -d
```

#### Rolling Update Strategy:
- Runs **2 replicas** of the application container (`app`).
- `update_config.order: start-first`: Docker starts the new container first before stopping the old one.
- Reverse proxy probes `/readyz` every 3 seconds. When a container is restarting or draining, the proxy routes 100% of user traffic to the healthy replica.

#### Deployment Commands:
```bash
# 1. Build the new release container image:
docker compose build app

# 2. Perform rolling update without dropping traffic:
docker compose up -d --no-deps app

# 3. Reload proxy configuration if routing or SSL changed:
docker compose exec caddy caddy reload
# or for HAProxy: docker compose exec haproxy haproxy -sf $(pidof haproxy)
# or for Nginx: docker compose exec nginx nginx -s reload
```

### 3. Zero-Downtime on Kubernetes (Multi-Node Clusters)

The generated `deploy/k8s/app.yaml` manifest defines enterprise rolling update specifications:

#### Key Configurations:
1. **RollingUpdate Strategy**:
   ```yaml
   strategy:
     type: RollingUpdate
     rollingUpdate:
       maxSurge: 1        # Spawns new pod before terminating old pod
       maxUnavailable: 0  # Preserves 100% desired cluster capacity at all times
   ```
2. **PreStop Lifecycle Hook (`sleep 5`)**:
   ```yaml
   lifecycle:
     preStop:
       exec:
         command: ["/bin/sh", "-c", "sleep 5"]
   ```
   *Why `sleep 5`?* When a pod begins termination, `kube-proxy` and Ingress controllers require 1–3 seconds to purge the terminating pod's IP from active endpoint tables. The 5-second buffer ensures Ingress ceases routing new connections before the application receives `SIGTERM`.
3. **Native Health Probes**:
   - `readinessProbe` -> `/readyz`: Verifies database connectivity and module boot.
   - `livenessProbe` -> `/healthz`: Monitors Tokio runtime health.

#### Deployment Commands:
```bash
kubectl apply -f deploy/k8s/app.yaml
kubectl rollout status deployment/{app_name}-app
```
If a database connection failure or configuration error occurs in the new image, Kubernetes halts the rollout automatically, keeping existing pods serving traffic without user disruption.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Tiga Pilar Anti-Downtime di Syathir

Untuk melakukan pembaruan versi aplikasi (*rolling update*) tanpa memutus satu pun request yang sedang berjalan atau memicu error HTTP 502 Bad Gateway, tiga lapisan bekerja secara terpadu:

```text
                            Trafik Eksternal (Pengguna)
                                       │
                         ┌─────────────▼─────────────┐
                         │ Caddy / K8s Ingress Proxy │
                         └─────────────┬─────────────┘
                                       │ (Hanya mengarahkan ke instance READY)
                        ┌──────────────┴──────────────┐
                        ▼                             ▼
             ┌─────────────────────┐       ┌─────────────────────┐
             │ Pod 1 (Versi Lama)  │       │ Pod 2 (Versi Baru)  │
             │ Status: Terminating │       │ Status: Booting...  │
             │  - SIGTERM diterima │       │  - Migrasi selesai  │
             │  - preStop: sleep 5 │       │  - /readyz -> OK!   │
             │  - Graceful drain   │       │  - Trafik dialihkan │
             └─────────────────────┘       └─────────────────────┘
```

1. **Graceful Shutdown (Kernel Rust - `syathir-http`)**:
   Saat menerima sinyal `SIGTERM` atau `SIGINT` dari Docker atau Kubernetes:
   - Server Axum berhenti menerima koneksi baru seketika.
   - Request yang sedang diproses diberikan waktu untuk selesai secara bersih sebelum socket ditutup.
   - Pool koneksi database dan worker antrean di-flush serta dilepaskan dengan aman.
2. **Readiness Probe Aktif (`/readyz`)**:
   Reverse proxy (Caddy atau Kubernetes Ingress) **tidak akan pernah** mengarahkan trafik ke container baru sebelum koneksi database dan pemeriksaan kesiapan internal mengembalikan HTTP 200 OK.
3. **Strategi Rolling Update Start-Before-Stop**:
   Container versi baru wajib aktif dan lolos uji kesiapan **sebelum** container versi lama dimatikan (`maxSurge: 1, maxUnavailable: 0`).

### 2. Zero-Downtime pada Kiri & Docker Compose (Dukungan Multi-Proxy)

Syathir mendukung penuh **[Kiri](https://github.com/libracoder/kiri)** sebagai container runtime utama pengganti Docker Desktop:
- **Engine 100% Rust**: Menjalankan container langsung di kernel Linux/WSL2 (`/run/kiri/docker.sock`) atau Apple `Virtualization.framework` di macOS tanpa beban daemon `dockerd`/`containerd`.
- **Kompatibel Compose & Domain HTTPS `*.kiri.local`**: Seluruh file `compose.yml` / `docker-compose.yml` langsung berjalan dengan `syathir kiri up` (`kiri compose up -d`) lengkap dengan domain HTTPS lokal otomatis (`https://<container>.kiri.local`).
- **Tunnel Publik & Kubernetes Bawaan**: Bagikan port lokal ke internet dengan `syathir kiri share 8000` atau nyalakan cluster Kubernetes lokal dengan `syathir kiri k8s start`.

Setiap proyek Syathir baru menyertakan konfigurasi `docker-compose.yml` kelas produksi serta template siap pakai di bawah direktori `deploy/proxies/` untuk semua reverse proxy modern:

| Reverse Proxy | Direktori Profil | Mekanisme Health Check | Skenario Terbaik |
| :--- | :--- | :--- | :--- |
| **Pingora** *(Default — Cloudflare)* | `deploy/proxies/pingora/` | `HttpHealthCheck(/readyz)` | **100% Rust murni**, zero-GC pause, engine edge Cloudflare skala global |
| **Caddy** | `deploy/proxies/caddy/` | `health_uri /readyz` (Aktif 3s) | Auto-HTTPS, kompresi Zstandard, DX paling bersih |
| **Traefik** | `deploy/proxies/traefik/` | `loadbalancer.healthcheck.path=/readyz` | Auto-discovery otomatis via label container Docker |
| **HAProxy** | `deploy/proxies/haproxy/` | `option httpchk GET /readyz` | Jutaan koneksi bersamaan, throughput raw L7 tertinggi |
| **Nginx** | `deploy/proxies/nginx/` | `proxy_next_upstream error timeout http_502` | Infrastruktur enterprise klasik yang sudah ada |

#### Menjalankan Stack Sesuai Pilihan Proxy Anda:
```bash
# Opsi A: Cloudflare Pingora (Default — Gateway 100% Rust)
docker compose up -d

# Opsi B: Caddy (Auto-HTTPS)
docker compose -f deploy/proxies/caddy/docker-compose.caddy.yml up -d

# Opsi C: Traefik
docker compose -f deploy/proxies/traefik/docker-compose.traefik.yml up -d

# Opsi D: HAProxy
docker compose -f deploy/proxies/haproxy/docker-compose.haproxy.yml up -d

# Opsi E: Nginx
docker compose -f deploy/proxies/nginx/docker-compose.nginx.yml up -d
```

#### Strategi:
- Menjalankan **2 replika** container aplikasi (`app`).
- `update_config.order: start-first`: Docker Compose menjalankan container baru terlebih dahulu sebelum mematikan container lama.
- Reverse proxy memantau `/readyz` setiap 3 detik secara berkala. Jika salah satu container sedang restart, proxy secara otomatis mengalihkan 100% trafik ke replika yang sehat.

#### Perintah Deployment:
```bash
# 1. Build image rilis versi baru:
docker compose build app

# 2. Eksekusi rolling update tanpa memutus trafik:
docker compose up -d --no-deps app

# 3. Muat ulang konfigurasi proxy (bila ada perubahan domain/SSL):
docker compose exec caddy caddy reload
# atau untuk HAProxy: docker compose exec haproxy haproxy -sf $(pidof haproxy)
# atau untuk Nginx: docker compose exec nginx nginx -s reload
```

### 3. Zero-Downtime pada Kubernetes (Cluster Multi-Node)

Manifest `deploy/k8s/app.yaml` yang dihasilkan mendefinisikan standar rolling update kelas enterprise:

#### Konfigurasi Utama:
1. **Strategi RollingUpdate**:
   ```yaml
   strategy:
     type: RollingUpdate
     rollingUpdate:
       maxSurge: 1        # Menjalankan pod baru sebelum menghentikan pod lama
       maxUnavailable: 0  # Kapasitas pod aktif tidak boleh berkurang sama sekali
   ```
2. **PreStop Hook (`sleep 5`)**:
   ```yaml
   lifecycle:
     preStop:
       exec:
         command: ["/bin/sh", "-c", "sleep 5"]
   ```
   *Mengapa `sleep 5`?* Saat pod mulai dimatikan, `kube-proxy` dan Ingress membutuhkan waktu 1–3 detik untuk menghapus IP pod dari tabel rute aktif. Jeda 5 detik ini memastikan Ingress sudah berhenti mengirimkan request baru ke pod lama sebelum aplikasi menerima `SIGTERM`.
3. **Pemeriksaan Kesehatan Native**:
   - `readinessProbe` -> `/readyz`: Memastikan koneksi database dan inisialisasi modul siap.
   - `livenessProbe` -> `/healthz`: Memantau kesehatan runtime asynchronous Tokio.

#### Perintah Deployment:
```bash
kubectl apply -f deploy/k8s/app.yaml
kubectl rollout status deployment/{app_name}-app
```
Bila terjadi kegagalan koneksi database atau kesalahan konfigurasi pada image baru, Kubernetes secara otomatis menghentikan proses peluncuran (*halt rollout*) dan mempertahankan versi lama tetap melayani pengguna dengan aman.
