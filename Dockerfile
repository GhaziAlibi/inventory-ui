# inventory-ui, the generic image: one static binary (pages, styles and fonts built in) on an empty
# base. It has no inventory.md: a derived image adds one,
#   FROM ghcr.io/<owner>/inventory-ui@sha256:<digest>
#   COPY inventory.md /app/inventory.md
# or one is mounted at /app/inventory.md (INVENTORY_PATH).
#
# Base image pinned by digest (tag kept for readability).
FROM rust:1.99-alpine@sha256:44819b27be4c97b0e4d7203bd2e02c4820f97700211b6a37fb4c246a2de59383 AS build

# cargo-auditable records the crates in the binary, so image scanners (Trivy in CI) can check them
RUN cargo install cargo-auditable@0.7.8 --locked

WORKDIR /src

# Dependencies first, in their own layer: rebuilt only when Cargo.toml or Cargo.lock change
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
 && cargo auditable build --release --locked \
 && rm -rf src

COPY src ./src
COPY static ./static
# musl targets link statically: the binary needs nothing from the image
RUN touch src/main.rs src/lib.rs \
 && cargo auditable build --release --locked \
 && cp target/release/inventory-ui /inventory-ui

FROM scratch

COPY --from=build /inventory-ui /inventory-ui
# The licenses of the program and of the fonts built into it
COPY LICENSE /licenses/inventory-ui.txt
COPY static/fonts/LICENSE-*.txt /licenses/

ENV PORT=8080 \
    INVENTORY_PATH=/app/inventory.md

# The build this image is, shown in the page footer (set by the release pipeline)
ARG APP_VERSION=dev
ARG APP_COMMIT=dev
ENV APP_VERSION=$APP_VERSION \
    APP_COMMIT=$APP_COMMIT

# No user database in the image: a number, so Kubernetes can check runAsNonRoot
USER 1000:1000

EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 CMD ["/inventory-ui", "healthcheck"]

ENTRYPOINT ["/inventory-ui"]
