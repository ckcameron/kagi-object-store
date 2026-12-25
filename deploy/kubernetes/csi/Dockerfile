# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Full-feature optimized release by default; portable remains available for CI.
ARG KAGI_BUILD_PROFILE=full
FROM rust:1-trixie AS rust-build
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
RUN KAGI_HIP_ARCH="$KAGI_HIP_ARCH" KAGI_CUDA_ARCH="$KAGI_CUDA_ARCH" sh /tmp/kagi-build/build-release.sh "$KAGI_BUILD_PROFILE" --bin kagi-volume-nbd

FROM golang:1.25-bookworm AS go-build
WORKDIR /src
COPY deploy/kubernetes/csi/go.mod ./
COPY deploy/kubernetes/csi/*.go ./
RUN go mod tidy
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/kagi-csi .
RUN go version -m /out/kagi-csi

FROM debian:trixie-slim
ARG KAGI_BUILD_PROFILE
ARG KAGI_OPENCL_ICD=mesa
COPY deploy/container/install-deps.sh deploy/container/check-runtime.sh /tmp/kagi-build/
RUN KAGI_OPENCL_ICD="$KAGI_OPENCL_ICD" sh /tmp/kagi-build/install-deps.sh "$KAGI_BUILD_PROFILE" runtime && \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates nbd-client e2fsprogs util-linux kmod && rm -rf /var/lib/apt/lists/*
COPY --from=rust-build /opt/kagi /opt/kagi
COPY --from=rust-build /src/target/release/kagi-volume-nbd /usr/local/bin/kagi-volume-nbd
COPY --from=go-build /out/kagi-csi /usr/local/bin/kagi-csi
RUN ldconfig && KAGI_OPENCL_ICD="$KAGI_OPENCL_ICD" sh /tmp/kagi-build/check-runtime.sh "$KAGI_BUILD_PROFILE" /usr/local/bin/kagi-volume-nbd && rm -rf /tmp/kagi-build
# Rusticl supports Intel iris and AMD radeonsi render devices.
ENV RUSTICL_ENABLE=iris,radeonsi
ENTRYPOINT ["/usr/local/bin/kagi-csi"]
