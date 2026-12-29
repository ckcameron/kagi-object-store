<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Larger native benchmark lab

[Project home](../../../../README.md) · [Documentation map](../../../../docs/README.md) · [Reproduction (isolated local machine only)](#reproduction-isolated-local-machine-only) · [Observed boundary](#observed-boundary)

The topology models 12 voting storage hosts in four sites and twelve racks,
with six directory-backed disks per host and 256 MiB advertised capacity per
directory (18 GiB logical raw capacity, not preallocated). The planner
validates a Reed-Solomon 4+6 policy. The benchmark uses a single machine,
loopback TLS, no hardware acceleration and the portable optimized Rust release
build. The low-count simulation used to generate the plan is for this
disposable lab, not a durability claim.

The bounded script measures simultaneous native object PUTs and GETs, checks
each read byte-for-byte by SHA-256, observes live Raft quorum/commit advancement,
and verifies a logical delete followed by 404 for each generated key. It
records client wall-clock throughput, operation rates and nearest-rank p95
latency. It is not a production storage/network benchmark and the native Unix
identity headers are not a public authentication scheme.

## Reproduction (isolated local machine only)

From the repository root, build the portable optimized binaries:
```sh
cargo build --release --locked --bin kagi-config --bin kagi-cluster-host
```

Install Python BLAKE3 and Pillow, OpenSSL, and DejaVu Sans Mono fonts. Use a
disposable private work directory; keep the generated admission key and YAML
out of Git. The helper uses the repository's own bootstrap and configuration
functions with loopback ports and local directory backing. See the native
harness source in [console/start_native.py](../console/start_native.py).

```sh
BIN_DIR="$PWD/target/release" bash docs/media/reproduce/benchmark/run.sh "$PWD"
```

This creates a temporary plan, starts and stops only its own native processes,
and emits the JSON result and corresponding GIF into a new output directory
in the current directory. Review those files before publishing. It does not
provision disks, external hosts, cloud infrastructure, or existing data.

## Observed boundary

The initial optimized 12-node run verified all 32 × 4 KiB and 24 × 256 KiB
round trips but the 4 MiB native PUT phase returned a client-side broken pipe.
The current native `v6_put` extracts `Bytes` and does not override Axum's
default 2 MiB request-body limit; the console object-data route explicitly
sets a larger limit. This is consistent with the observed failure, but the
client did not receive an HTTP status, so no exact threshold was measured in
that attempt. The replayed benchmark uses 1 MiB as its largest workload.
Physical multi-site performance and larger S3/multipart transfers are not
established by this test.
