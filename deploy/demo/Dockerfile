# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Build the actual CPU-only cluster daemon from the checkout.
FROM rust:1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential cmake git pkg-config perl && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY benches ./benches
COPY src ./src
COPY vendor ./vendor
# The native security module imports shared ABI types from outside src/.
COPY security/kagi-guard-common/src/types.rs ./security/kagi-guard-common/src/types.rs
RUN cargo build --release --locked --bin kagi-cluster-host --bin kagi-config

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    b3sum ca-certificates openssl && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/kagi-cluster-host /usr/local/bin/kagi-cluster-host
COPY --from=build /src/target/release/kagi-config /usr/local/bin/kagi-config
COPY deploy/demo/bootstrap.sh /usr/local/bin/kagi-demo-bootstrap
ENV TOKIO_WORKER_THREADS=2 RAYON_NUM_THREADS=2
ENTRYPOINT ["/usr/local/bin/kagi-cluster-host"]
