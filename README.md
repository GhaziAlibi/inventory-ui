# inventory-ui

A read-only web view of a cluster's `inventory.md` next to the live state of the Kubernetes
cluster it describes. One page per application, with STAGING and PRODUCTION side by side above
the application's section of `inventory.md`. A platform page. Every other section as a document.

- **Live data:** the Kubernetes API, with the pod's ServiceAccount (`list` only; never Secrets or
  ConfigMaps). Cached 10 s. A resource that cannot be listed shows as unknown, never as healthy.
- **Health:** `ok`, `warn` (needs a look), `bad` (broken), `unknown` (could not tell), `idle`
  (nothing to judge yet, such as a CronJob before its first slot). Each page rolls up the worst.
  It checks:
  - Flux Kustomizations and GitRepositories
  - Deployments and StatefulSets: rollout, pod states, recent restarts, pods running a digest
    other than the one the manifest pins
  - CloudNativePG clusters: WAL archiving, base backups and their schedule
  - CronJobs: missed and failed runs
  - cert-manager certificates
  - nodes
- **Applications:** namespaces `<id>-staging` and `<id>-production`. A `## ` section of
  `inventory.md` whose first line is `<!-- app: <id> -->` is shown with that application.
- **Access:** Cloudflare Access in front. The app verifies the `Cf-Access-Jwt-Assertion` token
  again (RS256, team keys, issuer and AUD). `/healthz` and `/readyz` are the only open paths.
- **Pages:** server-rendered HTML. The Content-Security-Policy allows no scripts. The overview
  reloads every minute.

One static binary (Rust) with the styles and fonts built in, on an empty base image. It runs as
uid 1000 on a read-only filesystem.

## Screenshots

The fictional cluster `demo-1` with two applications, described by
[`example/inventory.md`](example/inventory.md).

**Overview:** one card per application, the platform, the sections of `inventory.md`.

![Overview](example/screenshots/overview.png)

**Application:** STAGING and PRODUCTION side by side, then the application's section of
`inventory.md`.

![Application page](example/screenshots/application.png)

**Platform:** nodes, Flux, hosts, certificates and every namespace that belongs to no application.

![Platform page](example/screenshots/platform.png)

**Docs:** every section of `inventory.md`.

![Docs page](example/screenshots/docs.png)

## Run it locally

```bash
APP_ENV=development ACCESS_DISABLED=true KUBE_FIXTURES=tests/fixtures \
INVENTORY_PATH=tests/fixtures/inventory.md CLUSTER_NAME=demo-1 cargo run
# http://localhost:8080: the fictional cluster in tests/fixtures, no Access check
```

Before a pull request: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
CI runs all three.

## inventory.md

```markdown
# Inventory

## Servers
...

## Shop (STAGING and PRODUCTION)
<!-- app: shop -->

| Item | Value |
|---|---|
| Repository | `example/shop` |
```

A section is everything from its `## ` heading to the next one. The text in parentheses shows
under the application's name. Raw HTML in the file shows as text. Unchecked `- [ ]` items are
counted as open items. [`example/`](example) has a complete file and explains each part. To
check a file the way the server reads it:

```bash
inventory-ui check inventory.md
```

It lists the sections and fails on:
- no sections
- an application id used twice
- a marker that is not the first line under its heading

## Deploy

The image holds no `inventory.md`. Either build a derived image in the repository that holds the
file:

```dockerfile
FROM ghcr.io/<owner>/inventory-ui@sha256:<digest>
COPY inventory.md /app/inventory.md
```

or mount the file at `/app/inventory.md`.

The ServiceAccount needs a ClusterRole with `list` on:

| API group | Resources |
|---|---|
| core | `namespaces`, `nodes`, `pods` |
| `apps` | `deployments`, `statefulsets` |
| `batch` | `cronjobs`, `jobs` |
| `networking.k8s.io` | `ingresses` |
| `cert-manager.io` | `certificates` |
| `kustomize.toolkit.fluxcd.io` | `kustomizations` |
| `source.toolkit.fluxcd.io` | `gitrepositories` |
| `postgresql.cnpg.io` | `clusters`, `backups`, `scheduledbackups` |

A missing CRD only marks that resource unknown.

## Settings

| Variable | |
|---|---|
| `ACCESS_TEAM_DOMAIN` | `<team>.cloudflareaccess.com` |
| `ACCESS_AUD` | AUD tag of the Access application (64 hex characters) |
| `ACCESS_DISABLED` | `true` only with `APP_ENV=development` |
| `CLUSTER_NAME` | shown in the header, default `cluster` |
| `INVENTORY_PATH` | default `/app/inventory.md` |
| `CACHE_TTL_MS` | live data cache, default `10000` |
| `KUBE_FIXTURES` | directory of `kubectl get <resource> -A -o json` files, development only |
| `PORT` | default `8080` |
| `LOG_LEVEL` | `debug`, `info` (default), `warn`, `error`; JSON lines on stdout |
| `APP_ENV`, `APP_VERSION`, `APP_COMMIT` | environment and build, shown in logs and the footer |
| `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES` | traces over OTLP/HTTP, off when the endpoint is unset |

## Commands

| Command | |
|---|---|
| `inventory-ui` | serve the pages |
| `inventory-ui check [path]` | check an inventory.md (default `INVENTORY_PATH`, then `./inventory.md`) |
| `inventory-ui healthcheck` | the image's health check: `GET /healthz` on the local server |

`tests/fixtures` holds the objects of a fictional cluster, `demo-1`, and an example
`inventory.md`.

## License

[MIT](LICENSE). The IBM Plex fonts in `static/fonts` are under the SIL Open Font License 1.1 (see
the license files there). The image carries both in `/licenses`.
