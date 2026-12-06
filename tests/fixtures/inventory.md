# Inventory

An example `inventory.md` for the fictional cluster `demo-1` in this directory. Real values only, never secrets: passwords and tokens live in a secrets manager.

## Servers

| | `demo-1` |
|---|---|
| Role | Single-node K3s cluster: STAGING and PRODUCTION apps |
| Public IPv4 | `192.0.2.10` (documentation range) |
| Kubernetes | K3s `v1.37.2+k3s1` |

### `demo-1`

- **Users:** `admin` (sudo, key only).
- **Firewall:** 22, 80 and 443 open; 6443 closed.

## Cloudflare: zone `example.com`

| Record | Value |
|---|---|
| `shop`, `www.shop`, `staging.shop` | proxied, made by ExternalDNS |
| `blog` | proxied, made by ExternalDNS |

## GitHub

| Item | Value |
|---|---|
| Cluster repository | `example/cluster-config` (Flux path `clusters/demo-1`) |
| Release bot | GitHub App that opens the deploy pull requests |

## Shop (STAGING and PRODUCTION)
<!-- app: shop -->

| Item | Value |
|---|---|
| Repository | `example/shop` |
| Images | `ghcr.io/example/shop-app`, `ghcr.io/example/shop-runner` |
| Hosts | STAGING `staging.shop.example.com`; PRODUCTION `shop.example.com`, `www.shop.example.com` |
| Backups | nightly base backup at 03:00 UTC, WAL archiving, 30 days |
| Restore test | 2026-12-01: STAGING restored from the backups, every table's row count equal |

## Blog (third-party, PRODUCTION only)
<!-- app: blog -->

| Item | Value |
|---|---|
| Image | `docker.io/example/blog` (pinned by digest) |
| Database | MySQL `blog-mysql`, dumped every 6 hours |

## Market (STAGING only)
<!-- app: market -->

| Item | Value |
|---|---|
| Repository | `example/market` |
| Host | `market.example.com` |

## Keeper (STAGING only)
<!-- app: keeper -->

PRODUCTION runs on another server and is never deployed from this cluster.

| Item | Value |
|---|---|
| API | `https://api-staging.keeper.example.com` |
| Backups | database nightly; key files by the CronJob `keys-backup` (03:30 UTC) |

## Inventory UI (PRODUCTION)
<!-- app: inventory -->

| Item | Value |
|---|---|
| URL | `https://inventory.example.com`, behind Cloudflare Access |
| Application sections | a section whose first line is `<!-- app: <id> -->` belongs to the namespaces `<id>-staging` and `<id>-production` |

## Open items

- [ ] Off-server backups of the K3s datastore.
- [ ] Firewall rules in front of the server.
- [x] Restore test of the Shop database.
