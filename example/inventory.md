# Inventory

Real values for the machines and services of the `demo-1` cluster. No secrets here: passwords,
keys and tokens live in the password manager or the secrets manager. Keep this file private: the
origin IP must not be public.

## Servers

| | `demo-1` |
|---|---|
| Role | Single-node K3s cluster: STAGING + PRODUCTION apps |
| Provider | Dedicated server |
| Public IPv4 | `192.0.2.10` |
| Public IPv6 | `2001:db8::10` |
| OS | Ubuntu 26.04 LTS |
| Kubernetes | K3s `v1.37.2+k3s1` |
| GitOps | Flux `v2.10.1` |
| CPU / RAM | 8 CPU / 64 GB |
| Disks | 2 × 480 GB SSD, RAID 1 |
| Runbook | `k3s-setup.md`, then `platform.md` |
| SSH alias (laptop) | `demo-1` |

### `demo-1`

- **Users:** `ubuntu` (admin, sudo, key only).
- **SSH:** password and root login disabled; fail2ban and unattended-upgrades on.
- **Firewall:** ufw allows 22, 80, 443 and the K3s pod and Service ranges. Ports 80 and 443
  accept only Cloudflare's IP ranges (DaemonSet `edge-firewall`).
- **K3s config:** `secrets-encryption: true`. Bundled Traefik, ServiceLB, local-path storage,
  metrics-server.
- **Access:** no kubeconfig on the laptop; read-only checks over SSH.

#### Cluster components (all applied by Flux from `example/cluster-config`)

| Flux Kustomization | Depends on | Contents |
|---|---|---|
| `flux-system` | — | Flux itself, path `clusters/demo-1` |
| `platform-secrets` | — | Secret `cloudflare-api-token` for cert-manager and ExternalDNS |
| `platform` | `platform-secrets` | Traefik overrides, cert-manager, ExternalDNS, CloudNativePG, monitoring |
| `platform-configs` | `platform` | ClusterIssuer `letsencrypt` (DNS-01, Cloudflare) |
| `shop-staging`, `shop-production`, `blog-production` | `platform-configs` | one per application and environment, `applications/<app>/<environment>` |

- **Traefik:** HTTP → HTTPS redirect, Cloudflare IP ranges trusted for `X-Forwarded-For`.
- **ExternalDNS:** domain allow-list `example.com`, `upsert-only`, proxied records.
- **CloudNativePG:** operator and Barman Cloud plugin in `cnpg-system`.

## Secrets manager: workspace `platform` (used by the cluster and CI)

| Item | Value |
|---|---|
| Project | `platform` |
| Environments | `cert-manager`, `external-dns` (`CF_API_TOKEN`); `release-bot` (`GH_APP_CLIENT_ID`, `GH_APP_PRIVATE_KEY`) |
| Application projects | `shop` (`staging`, `production`); `blog` (`production`) |
| Backups | `backups-staging`, `backups-production`: object storage key per bucket |
| Provider `demo-1` (Kubernetes) | ServiceAccounts `secrets-reader` of any namespace → read only, 15 min |
| Provider `github` (GitHub Actions) | `repository_owner == example` and `ref == refs/heads/main` → `release-bot`, read only, 15 min |

## Cloudflare: zone `example.com`

| Record | Type | Target | Proxy | Notes |
|---|---|---|---|---|
| `shop` | A | `192.0.2.10` | Proxied | Shop PRODUCTION (ExternalDNS) |
| `www.shop` | A | `192.0.2.10` | Proxied | redirect to `shop` (ExternalDNS) |
| `staging.shop` | A | `192.0.2.10` | Proxied | Shop STAGING (ExternalDNS) |
| `blog` | A | `192.0.2.10` | Proxied | Blog (ExternalDNS) |
| `monitor` | A | `192.0.2.10` | Proxied | Grafana, behind Cloudflare Access |
| `example.com` | MX | mail provider | DNS only | |
| `_dmarc` | TXT | `p=none` | DNS only | |

Zone settings: SSL/TLS **Full (strict)**, Authenticated Origin Pulls on, Always Use HTTPS on,
minimum TLS 1.2. Managed by OpenTofu.

## Cloudflare: account

| Item | Value |
|---|---|
| R2 bucket | `demo-1-tofu-state` (OpenTofu state) |
| R2 buckets | `demo-1-backups-staging`, `demo-1-backups-production` |
| API token (cert-manager / ExternalDNS) | DNS Edit + Zone Read, IP filter `192.0.2.10` → secrets manager `platform/cert-manager`, `platform/external-dns` |
| API token (OpenTofu) | DNS, zone settings, R2, Access → secrets manager `platform/opentofu` |

## GitHub

| Item | Value |
|---|---|
| This repository | `example/infra` (private) |
| Cluster GitOps repository | `example/cluster-config` (private), Flux path `clusters/demo-1` |
| `cluster-config` workflow | `tofu.yml`: PR → plan, `main` → apply |
| Release actions | `publish-image`, `promote` and the secrets manager's `github-app-token`, pinned by commit SHA |
| Release GitHub App | `demo-1-release`, installed only on `example/cluster-config`; opens the deploy pull requests of every app |
| Monitoring | Grafana `https://monitor.example.com` behind Cloudflare Access; logs, metrics and traces kept 14 days; alerts to chat |

## Shop (STAGING and PRODUCTION)
<!-- app: shop -->

| Item | Value |
|---|---|
| Repository | `example/shop` (private) |
| Images | `ghcr.io/example/shop-app` (web and API), `ghcr.io/example/shop-runner` (background jobs), private |
| Hosts | STAGING `staging.shop.example.com`; PRODUCTION `shop.example.com`, `www.shop.example.com` (301 to the apex) |
| Namespace / Flux | `shop-staging`, `shop-production` / Kustomizations of the same names |
| Database | CloudNativePG `shop-db`, one instance per environment |
| Secrets | secrets manager `shop/<env>` → Secret `shop-env` |
| Backups | database: Barman Cloud `demo-1-backups-<env>/shop` (WAL + nightly 03:00 UTC); key files: CronJob `keys-backup` (03:30 UTC); 30 days |
| Restore test | STAGING database rebuilt from object storage: every table's row count equal to the live database |
| Rollback test | PRODUCTION rolled back by reverting the deploy pull request, healthy within a minute |
| Release | merge to `main` → image → STAGING pull request merged after its checks → PRODUCTION pull request merged by a human |
| Monitoring | logs (`app=shop`, `env`), `/metrics`, traces |
| Status page | `status.shop.example.com` |

## Blog (third-party, PRODUCTION only)
<!-- app: blog -->

| Item | Value |
|---|---|
| Host | `https://blog.example.com` (ExternalDNS, proxied; certificate `blog-tls`) |
| Admin | `/admin/` behind Cloudflare Access |
| Image | `docker.io/example/blog:6.78.0`, pinned by digest |
| Database | MySQL `8.4.11`, StatefulSet `blog-mysql` |
| Content | PVC `blog-content` 10 Gi |
| Namespace / Flux | `blog-production` / Kustomization `blog-production` |
| Secrets | secrets manager `blog/production` → Secret `blog-env` |
| Backups | restic `demo-1-backups-production/blog/restic`: `database-backup` (every 6 h at :15), `volume-backup` (content, 03:45 UTC); 30 days |
| Restore test | not done yet |
| Monitoring | logs only (third-party); pod and backup alerts |

## Open items

- [ ] Restore test of the blog: database and content.
- [ ] Back up the K3s datastore and token off-server.
- [ ] Add a second node.
- [x] Pin every image by digest.
