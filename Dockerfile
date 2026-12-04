# syntax=docker/dockerfile:1.7

ARG RUST_VERSION=1.85-bookworm
# D014 : feature `onnx-embed` désactivée par défaut pour conserver une image minimale.
ARG CARGO_FEATURES=""

FROM rust:${RUST_VERSION} AS dev
WORKDIR /app
RUN rustup component add clippy rustfmt
ENV CARGO_TERM_COLOR=always

FROM dev AS builder
ARG CARGO_FEATURES
COPY Cargo.toml Cargo.lock* ./
COPY migrations ./migrations
COPY packs ./packs
COPY src ./src
COPY tests ./tests
RUN if [ -n "${CARGO_FEATURES}" ]; then \
      cargo build --release --features "${CARGO_FEATURES}"; \
    else \
      cargo build --release; \
    fi

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --home-dir /home/trimtab --uid 10001 trimtab

WORKDIR /app
COPY --from=builder /app/target/release/trimtab /usr/local/bin/trimtab
COPY packs /config/packs

RUN mkdir -p /data /models /tmp/trimtab-work \
    && chown -R trimtab:trimtab /data /models /config /tmp/trimtab-work

USER trimtab
EXPOSE 7420

ENV TRIMTAB_BIND="0.0.0.0:7420" \
    TRIMTAB_DB_PATH="/data/trimtab.db" \
    TRIMTAB_PACKS_DIR="/config/packs" \
    TRIMTAB_WORK_DIR="/tmp/trimtab-work" \
    TRIMTAB_QDRANT_URL="http://qdrant:6334" \
    TRIMTAB_LLM_MODE="off"

HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -fsS http://127.0.0.1:7420/healthz >/dev/null || exit 1

ENTRYPOINT ["trimtab"]
CMD ["serve"]
