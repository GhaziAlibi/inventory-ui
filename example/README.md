# Example inventory.md

[`inventory.md`](inventory.md) describes a fictional single-node K3s cluster, `demo-1`, with two
applications: `shop` (STAGING and PRODUCTION) and `blog` (a third-party image, PRODUCTION only).
All names, addresses and values are made up. This page shows how inventory-ui reads it;
[`screenshots/`](screenshots) shows the pages it gives.

## Structure

The file follows one layout: shared infrastructure first, one section per application, open
items last.

```markdown
# Inventory                                ← title of the docs page (default "Inventory")

Real values for the machines …              ← introduction, shown on /docs

## Servers                                 ← a section: everything up to the next ##
### `demo-1`                               ← sub-headings stay inside their section
#### Cluster components

## Secrets manager: workspace `platform` (used by the cluster and CI)
## Cloudflare: zone `example.com`
## Cloudflare: account
## GitHub

## Shop (STAGING and PRODUCTION)           ← "Shop" is the name, the text in parentheses shows under it
<!-- app: shop -->                         ← first line: this section belongs to application "shop"

## Blog (third-party, PRODUCTION only)
<!-- app: blog -->

## Open items
- [ ] Add a second node.                   ← counted as an open item
- [x] Pin every image by digest.           ← done, not counted
```

Each application section is a table of `Item | Value` rows: repository, image, hosts, namespace and Flux Kustomization, database,
secrets, backups, restore test, monitoring.

## Rules

| What | How |
|---|---|
| Section | starts at a line beginning with `## ` and ends at the next one |
| Application section | its first non-empty line is `<!-- app: <id> -->`; `<id>` is lowercase letters, digits and dashes |
| Application namespaces | `<id>-staging` and `<id>-production` |
| Name | heading text before `:` or `(`, the whole heading otherwise |
| Qualifier | text in parentheses at the end of the heading, shown under the name |
| Open items | unchecked `- [ ]` items, counted per section and on the overview |
| HTML comments | a line holding only a comment is removed; other raw HTML shows as text |
| Links | links to other sites open in a new tab |

## Where each part shows

| Part of the file | Page |
|---|---|
| Title and introduction | `/docs`, above the list of every section ([screenshot](screenshots/docs.png)) |
| Application section (`shop`, `blog`) | a card on the overview ([screenshot](screenshots/overview.png)); `/apps/<id>`, below the live STAGING and PRODUCTION state ([screenshot](screenshots/application.png)) |
| Other section (`Servers`, `Cloudflare: zone example.com`, `GitHub`, `Open items`, …) | listed on the overview; `/docs/<slug>`, e.g. `/docs/github` |

An application marked in the file shows on the overview even before its namespaces exist.
Namespaces that belong to no application show on `/platform` ([screenshot](screenshots/platform.png)),
which uses nothing from the file.

## Check it

```bash
cargo run -- check example/inventory.md
```

## Deploy it

[`Dockerfile`](Dockerfile) builds a derived image with the file at `/app/inventory.md`.

Keep secrets out of the file: anyone who can open the pages can read it.
