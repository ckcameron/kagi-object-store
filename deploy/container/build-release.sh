#!/bin/sh
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
set -eu
profile=${1:?profile required}; shift
case "$profile" in
    full)
        # Debian's nvcc 12.4 expects GCC 13 or older; HIP uses its own clang.
        export CXX=g++-13 CC=gcc-13 HIP_PLATFORM=amd ROCM_PATH=/usr
        # Explicit code objects enable builds on GPU-less CI runners.
        export KAGI_HIP_ARCH=${KAGI_HIP_ARCH:-gfx900,gfx906,gfx908,gfx90a,gfx1030,gfx1100,gfx1103}
        export KAGI_CUDA_ARCH=${KAGI_CUDA_ARCH:-75,80,86,89,90}
        export CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
        exec cargo build --release --locked --all-features "$@" ;;
    portable)
        # No GPU SDKs, but retain runtime-dispatched CPU acceleration, QUIC,
        # RDMA, SCSI and userspace eBPF support.
        exec cargo build --release --locked --no-default-features --features isa-l,ipp,aocl,quic,rdma,scsi-target,ebpf "$@" ;;
    *) echo "Unknown profile: $profile" >&2; exit 2 ;;
esac
