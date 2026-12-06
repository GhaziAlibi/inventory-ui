# Example inventory.md

[`inventory.md`](inventory.md) describes a fictional cluster, `acme-1`, with two applications.
This page shows how inventory-ui reads it.

## Structure

```markdown
# Acme platform                       ← title of the docs page (default "Inventory")

Text before the first ## …            ← introduction, shown on /docs

## Servers                            ← a section: everything up to the next ##
### acme-1                            ← sub-headings stay inside their section

## Shop (STAGING and PRODUCTION)      ← "Shop" is the name, the text in parentheses shows under it
<!-- app: shop -->                    ← first line: this section belongs to application "shop"

## Blog: third-party image (PRODUCTION only)
<!-- app: blog -->                    ← the name is the text before ":", here "Blog"

## Open items
- [ ] Add a second node               ← counted as an open item
- [x] Pin every image by digest       ← done, not counted
```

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
| Title and introduction | `/docs`, above the list of every section |
| Application section (`shop`, `blog`) | `/apps/shop`, `/apps/blog`, below the live STAGING and PRODUCTION state |
| Other section (`Servers`, `DNS: example.com`, `Backups`, `Open items`) | `/docs/<slug>`, e.g. `/docs/dns-example-com` |

An application marked in the file shows on the overview even before its namespaces exist.
Namespaces that belong to no application show on `/platform`.

## Check it

```bash
cargo run -- check example/inventory.md
```

## Deploy it

[`Dockerfile`](Dockerfile) builds a derived image with the file at `/app/inventory.md`.

Keep secrets out of the file: anyone who can open the pages can read it.
