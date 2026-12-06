# Acme platform

What runs on the `acme-1` cluster and how it is wired. This text, before the first `## `, is the
introduction of the docs page.

## Servers

| Name | Role | Address |
|---|---|---|
| `acme-1` | k3s server, all workloads | `192.0.2.10` |

### acme-1

- Debian 13, k3s
- Disks: one NVMe, 512 GB

## DNS: example.com

| Record | Points to |
|---|---|
| `shop.example.com` | `acme-1` |
| `staging.shop.example.com` | `acme-1` |
| `blog.example.com` | `acme-1` |

## Shop (STAGING and PRODUCTION)
<!-- app: shop -->

The online shop. Namespaces `shop-staging` and `shop-production`.

| Item | Value |
|---|---|
| Repository | `acme/shop` |
| Image | `ghcr.io/acme/shop-app` |
| Database | PostgreSQL, one instance per environment |
| URL | <https://shop.example.com> |

### Release

A merge to `main` builds the image, deploys it to STAGING, then opens the PRODUCTION pull
request for a human to merge.

## Blog: third-party image (PRODUCTION only)
<!-- app: blog -->

| Item | Value |
|---|---|
| Image | an upstream image, pinned by digest |
| URL | <https://blog.example.com> |

## Backups

Databases are backed up every night to object storage, kept 30 days.

## Open items

- [ ] Add a second node
- [ ] Test a database restore on STAGING
- [x] Pin every image by digest
