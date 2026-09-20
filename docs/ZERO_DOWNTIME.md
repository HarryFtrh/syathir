# Anti-Downtime & Zero-Downtime Deployment Guide in Syathir

Production deployment guide for zero-downtime rolling updates in Syathir applications running on **Docker Compose** and **Kubernetes**.

---

## 1. The Three Pillars of Zero-Downtime in Syathir

To perform rolling updates without dropping a single in-flight client request or triggering HTTP 502 Bad Gateway errors, three layers work in concert:

```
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
   When receiving `SIGTERM` / `SIGINT` from Docker or Kubernetes:
   - The server stops accepting new connections.
   - Ongoing in-flight requests are completed cleanly before socket termination.
   - Database connection pools and worker queues are flushed and released cleanly.
2. **Active Readiness Probe (`/readyz`)**:
   Reverse proxies (Caddy or Kubernetes Ingress) **NEVER** route traffic to a newly spawned container until the database connection and readiness probe (`db.ping()`) return HTTP 200 OK.
3. **Start-Before-Stop Rolling Updates**:
   New containers must boot and pass readiness checks **before** old containers are drained and stopped (`maxSurge: 1, maxUnavailable: 0`).

---

## 2. Zero-Downtime on Docker Compose (Single Host / VM)

Every newly generated Syathir project includes a production-grade `docker-compose.yml` and `Caddyfile`:

### Strategy:
- Runs **2 replicas** of the `app` container.
- `update_config.order: start-first`: Docker Compose starts the new container first before terminating the old one.
- Caddy continuously monitors `/readyz` every 3 seconds. If one container is restarting, Caddy **automatically routes 100% of traffic to the healthy replica**.

### Deployment Commands:
```bash
# 1. Build new release image
docker compose build app

# 2. Sequentially rolling-update containers without dropping traffic
docker compose up -d --no-deps app

# 3. Reload Caddy configuration (if domain / SSL changes)
docker compose exec caddy caddy reload
```

---

## 3. Zero-Downtime on Kubernetes (Multi-Node Clusters)

The generated `deploy/k8s/app.yaml` manifest defines enterprise-grade rolling update behavior:

### Key Features:
1. **RollingUpdate Strategy**:
   ```yaml
   strategy:
     type: RollingUpdate
     rollingUpdate:
       maxSurge: 1        # Spin up new pod before terminating old pod
       maxUnavailable: 0  # Never reduce cluster capacity below desired replicas
   ```
2. **PreStop Hook (`sleep 5`)**:
   ```yaml
   lifecycle:
     preStop:
       exec:
         command: ["/bin/sh", "-c", "sleep 5"]
   ```
   *Why `sleep 5`?* When a pod begins termination, `kube-proxy` and Ingress controllers require 1–3 seconds to remove the terminating pod's IP from active endpoint tables. The 5-second buffer ensures Ingress stops routing new connections to the old pod before the application receives `SIGTERM`.
3. **Native Probes**:
   - `readinessProbe` -> `/readyz`: Ensures traffic only hits pods that have passed database pings and boot validation.
   - `livenessProbe` -> `/healthz`: Monitors Tokio runtime health.

### Deployment Commands:
```bash
kubectl apply -f deploy/k8s/app.yaml
kubectl rollout status deployment/{app_name}-app
```
If a database connection error or bad configuration occurs in the new image, Kubernetes halts the rollout and keeps the old version serving traffic safely without user disruption.
