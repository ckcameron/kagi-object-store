# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Full-feature optimized release by default; portable is the small CPU demo.
ARG KAGI_BUILD_PROFILE=full
FROM docker.io/library/rust:1-trixie AS build
ARG KAGI_BUILD_PROFILE
ARG KAGI_HIP_ARCH=gfx900,gfx906,gfx908,gfx90a,gfx1030,gfx1100,gfx1103
ARG KAGI_CUDA_ARCH=75,80,86,89,90
COPY deploy/container/install-deps.sh deploy/container/build-release.sh /tmp/kagi-build/
RUN sh /tmp/kagi-build/install-deps.sh "$KAGI_BUILD_PROFILE" build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY benches ./benches
COPY src ./src
COPY vendor ./vendor
COPY cuda ./cuda
COPY hip ./hip
COPY native ./native
COPY security/kagi-guard-common/src/types.rs ./security/kagi-guard-common/src/types.rs
RUN KAGI_HIP_ARCH="$KAGI_HIP_ARCH" KAGI_CUDA_ARCH="$KAGI_CUDA_ARCH" sh /tmp/kagi-build/build-release.sh "$KAGI_BUILD_PROFILE" --bin kagi-cluster-host --bin kagi-config

FROM docker.io/library/debian:trixie-slim
ARG KAGI_BUILD_PROFILE
ARG KAGI_OPENCL_ICD=mesa
COPY deploy/container/install-deps.sh deploy/container/check-runtime.sh /tmp/kagi-build/
RUN KAGI_OPENCL_ICD="$KAGI_OPENCL_ICD" sh /tmp/kagi-build/install-deps.sh "$KAGI_BUILD_PROFILE" runtime && \
    apt-get update && apt-get install -y --no-install-recommends b3sum ca-certificates openssl && rm -rf /var/lib/apt/lists/*
COPY --from=build /opt/kagi /opt/kagi
COPY --from=build /src/target/release/kagi-cluster-host /usr/local/bin/kagi-cluster-host
COPY --from=build /src/target/release/kagi-config /usr/local/bin/kagi-config
COPY deploy/demo/bootstrap.sh /usr/local/bin/kagi-demo-bootstrap
RUN ldconfig && KAGI_OPENCL_ICD="$KAGI_OPENCL_ICD" sh /tmp/kagi-build/check-runtime.sh "$KAGI_BUILD_PROFILE" /usr/local/bin/kagi-cluster-host /usr/local/bin/kagi-config && rm -rf /tmp/kagi-build
ENV TOKIO_WORKER_THREADS=2 RAYON_NUM_THREADS=2
# Rusticl supports Intel iris and AMD radeonsi render devices.
ENV RUSTICL_ENABLE=iris,radeonsi
ENTRYPOINT ["/usr/local/bin/kagi-cluster-host"]
