# syntax=docker/dockerfile:1.7

# Image Rust épinglée (version + digest multi-arch reproductible — D009/D015).
ARG RUST_IMAGE=rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85
# D014 : feature `onnx-embed` désactivée par défaut pour conserver une image minimale.
ARG CARGO_FEATURES=""

FROM ${RUST_IMAGE} AS dev
WORKDIR /app
RUN rustup component add clippy rustfmt
ENV CARGO_TERM_COLOR=always

FROM dev AS builder
ARG CARGO_FEATURES
COPY Cargo.toml Cargo.lock* ./
COPY migrations ./migrations
COPY packs ./packs
COPY templates ./templates
COPY src ./src
COPY tests ./tests
RUN if [ -n "${CARGO_FEATURES}" ]; then \
      cargo build --release --features "${CARGO_FEATURES}"; \
    else \
      cargo build --release; \
    fi

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git openssh-client \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --home-dir /home/trimtab --uid 10001 trimtab

WORKDIR /app
COPY --from=builder /app/target/release/trimtab /usr/local/bin/trimtab
COPY packs /config/packs

RUN mkdir -p /data /data/packs /models /vault /design /run/secrets /tmp/trimtab-work \
    && chown -R trimtab:trimtab /data /models /config /vault /design /tmp/trimtab-work

USER trimtab
EXPOSE 7420

ENV TRIMTAB_BIND="0.0.0.0:7420" \
    TRIMTAB_DB_PATH="/data/trimtab.db" \
    TRIMTAB_PACKS_DIR="/config/packs" \
    TRIMTAB_DATA_PACKS_DIR="/data/packs" \
    TRIMTAB_WORK_DIR="/tmp/trimtab-work" \
    TRIMTAB_QDRANT_URL="http://qdrant:6333" \
    TRIMTAB_LLM_MODE="off" \
    TRIMTAB_REPLICATION_POLL_SECS="30" \
    TRIMTAB_VAULT_ROOT="/vault" \
    TRIMTAB_DESIGN_ROOT="/design"

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -fsS http://127.0.0.1:7420/healthz >/dev/null || exit 1

ENTRYPOINT ["trimtab"]
CMD ["serve"]
