# Inventory

Real values for the machines and services of the Acme platform. No secrets here: passwords, keys
and tokens live in the password manager or the secrets manager. Keep this file private: the origin
IPs must not be public.

## Servers

| | `edge-1` | `k3s-1` |
|---|---|---|
| Role | Secrets manager PRODUCTION, outside the cluster | Single-node K3s cluster: STAGING + PRODUCTION apps |
| Provider | VPS | Dedicated server |
| Public IPv4 | `198.51.100.20` | `192.0.2.10` |
| Public IPv6 | not recorded | `2001:db8::10` |
| OS | Ubuntu 26.04 LTS | Ubuntu 26.04 LTS |
| Kubernetes | — | K3s `v1.37.2+k3s1` |
| GitOps | — | Flux `v2.10.1` |
| CPU / RAM | 4 CPU / 8 GB | 8 CPU / 64 GB |
| Disks | 80 GB SSD | 2 × 480 GB SSD, RAID 1 |
| Runbook | `edge-setup.md` | `k3s-setup.md` |
| SSH alias (laptop) | `edge-1` | `k3s-1` |

### `edge-1`

- **Users:** `ubuntu` (admin, sudo, key only); `deploy` (CI, docker group, no sudo).
- **SSH:** password and root login disabled.
- **Firewall:** ufw allows 22 and 443.
- **Reverse proxy:** Traefik, port 443 only, Cloudflare Origin CA certificate, Authenticated
  Origin Pulls required.
- **Secrets manager:** `/opt/secrets`, Docker Compose: `postgres`, `server`.
- **Backups:** nightly database dump to object storage, 30 days.

### `k3s-1`

- **Users:** `ubuntu` (admin, sudo, key only).
- **SSH:** password and root login disabled; fail2ban and unattended-upgrades on.
- **Firewall:** ufw allows 22, 80, 443 and the K3s pod and Service ranges. Ports 80 and 443
  accept only Cloudflare's IP ranges.
- **K3s config:** `secrets-encryption: true`. Bundled Traefik, ServiceLB, local-path storage,
  metrics-server.
- **Access:** no kubeconfig on the laptop; read-only checks over SSH.

#### Cluster components (all applied by Flux from `acme/gitops`)

| Flux Kustomization | Depends on | Contents |
|---|---|---|
| `flux-system` | — | Flux itself |
| `platform-secrets` | — | Secret `cloudflare-api-token` for cert-manager and ExternalDNS |
| `platform` | `platform-secrets` | Traefik overrides, cert-manager, ExternalDNS |
| `platform-configs` | `platform` | ClusterIssuer `letsencrypt` (DNS-01, Cloudflare) |

- **Traefik:** HTTP → HTTPS redirect, Cloudflare IP ranges trusted for `X-Forwarded-For`.
- **ExternalDNS:** domain allow-list `example.net`, `upsert-only`, proxied records.

## Secrets manager: workspace `platform` (used by the cluster and CI)

| Item | Value |
|---|---|
| Project | `platform` |
| Environments | `cert-manager`, `external-dns` (`CF_API_TOKEN`); `release-bot` (`GH_APP_CLIENT_ID`, `GH_APP_PRIVATE_KEY`) |
| Application projects | `shop` (`staging`, `production`); `blog` (`production`); `market` (`staging`) |
| Backups | `backups-staging`, `backups-production`: object storage key per bucket |
| Provider `k3s-1` (Kubernetes) | ServiceAccounts `secrets-reader` of any namespace → read only, 15 min |
| Provider `github` (GitHub Actions) | `repository_owner == acme` and `ref == refs/heads/main` → `release-bot`, read only, 15 min |

## Cloudflare: zone `example.com`

| Record | Type | Target | Proxy | Notes |
|---|---|---|---|---|
| `secrets` | A | `198.51.100.20` | Proxied | Secrets manager PRODUCTION |
| `secrets-staging` | A | `192.0.2.10` | Proxied | Secrets manager STAGING on `k3s-1` |
| `example.com` | MX | mail provider | DNS only | |
| `_dmarc` | TXT | `p=none` | DNS only | |

Zone settings: SSL/TLS **Full (strict)**, Authenticated Origin Pulls on, Always Use HTTPS on.

## Cloudflare: zone `example.net`

- **Managed by OpenTofu:** SSL/TLS Full (strict), Always Use HTTPS, minimum TLS 1.2.
- **DNS:** application records created by ExternalDNS from Ingress resources.

## Cloudflare: account

| Item | Value |
|---|---|
| R2 bucket | `acme-tofu-state` (OpenTofu state) |
| R2 buckets | `k3s-1-backups-staging`, `k3s-1-backups-production` |
| API token (cert-manager / ExternalDNS) | DNS Edit + Zone Read, IP filter `k3s-1` → secrets manager `platform/cert-manager`, `platform/external-dns` |
| API token (OpenTofu) | DNS, zone settings, R2, Access → secrets manager `platform/opentofu` |

## GitHub

| Item | Value |
|---|---|
| This repository | `acme/infra` (private) |
| Cluster GitOps repository | `acme/gitops` (private), Flux path `clusters/k3s-1` |
| `gitops` workflow | `tofu.yml`: PR → plan, `main` → apply |
| Release actions | `publish-image`, `release-bot-token`, `promote`, pinned by commit SHA |
| Release GitHub App | `acme-release`, installed only on `acme/gitops`; opens the deploy pull requests of every app |
| Monitoring | Grafana `https://monitor.example.net` behind Cloudflare Access; logs, metrics and traces kept 14 days; alerts to chat |

## Shop (STAGING and PRODUCTION)
<!-- app: shop -->

| Item | Value |
|---|---|
| Repository | `acme/shop` (private) |
| Image | `ghcr.io/acme/shop-app` (private) |
| Hosts | STAGING `staging.shop.example.net`; PRODUCTION `shop.example.net` |
| Database | CloudNativePG `shop-db`, 10 Gi |
| Secrets | secrets manager `shop/<env>` → Secret `shop-env` |
| Backups | Barman Cloud `k3s-1-backups-<env>/shop` (WAL + nightly 03:00 UTC), 30 days |
| Restore test | STAGING database rebuilt from object storage; every table's row count equal to the live database |
| Rollback test | PRODUCTION rolled back by reverting the deploy pull request, healthy |
| Monitoring | logs (`app=shop`, `env`), `/metrics`, traces |
| Status page | `status.shop.example.net` |

## Blog (third-party, PRODUCTION only)
<!-- app: blog -->

| Item | Value |
|---|---|
| Host | `https://blog.example.net` (ExternalDNS, proxied) |
| Admin | `/admin/` behind Cloudflare Access |
| Image | upstream blog image, pinned by digest |
| Database | MySQL StatefulSet `mysql`, 5 Gi |
| Content | PVC `blog-content` 10 Gi |
| Namespace / Flux | `blog-production` / Kustomization `blog-production` |
| Secrets | secrets manager `blog/production` → Secret `blog-env` |
| Backups | restic `k3s-1-backups-production/blog/restic`: database every 6 h, content nightly, 30 days |
| Restore test | not done yet |
| Monitoring | logs only (third-party) |

## Market (STAGING only)
<!-- app: market -->

State: STAGING live. No PRODUCTION planned.

| Item | Value |
|---|---|
| Repository | `acme/market` (private) |
| Image | `ghcr.io/acme/market-app` (private) |
| STAGING | `https://market.example.net` |
| Namespace / Flux | `market-staging` / Kustomization `market-staging` |
| Database | CloudNativePG `market-db`, 5 Gi |
| Uploads | PVC `market-uploads` 5 Gi |
| Backups | database: Barman Cloud `k3s-1-backups-staging/market`; uploads: restic, nightly; 30 days |
| Restore test | database: done; uploads: not done yet |

## Secrets manager (STAGING only on the cluster)
<!-- app: secrets -->

State: STAGING live. PRODUCTION stays on `edge-1` and is never deployed from the cluster.

| Item | Value |
|---|---|
| Repository | `acme/secrets`, push to `dev` → STAGING |
| API | `https://secrets-staging.example.com` |
| Image | `ghcr.io/acme/secrets-server` (private), deployed by digest through a release-bot pull request |
| Namespace / Flux | `secrets-staging` / Kustomization `secrets-staging` |
| Database | CloudNativePG `secrets-db`, 5 Gi |
| Backups | Barman Cloud `k3s-1-backups-staging/secrets` (WAL + nightly) |

## Inventory UI (PRODUCTION)
<!-- app: inventory -->

| Item | Value |
|---|---|
| URL | `https://inventory.example.net`, behind Cloudflare Access; the app verifies the Access token again |
| Image | `ghcr.io/acme/inventory` (private): inventory-ui pinned by digest, plus this file |
| Release | on `main` when this file changes: `inventory-ui check`, image, then a release-bot pull request merged by a human |
| Namespace / Flux | `inventory-production` / Kustomization `inventory-production` |
| Cluster access | ServiceAccount `inventory-ui`: `list` only; no Secrets, no ConfigMaps, no writes |

## Open items

- [ ] Backups for `edge-1`.
- [ ] Restore test of the blog.
- [ ] Back up the K3s datastore and token off-server.
- [x] Pin every image by digest.
