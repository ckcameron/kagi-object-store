<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Kagi

![Kagi distributed object storage: planning, Raft metadata, erasure coding and operations console. Experimental, not production-ready.](docs/visual/kagi-banner.svg)

**Current source version: `0.0.2`.** [GitHub Releases](https://github.com/ckcameron/kagi-object-store/releases)

Version 0.0.2 normalizes the previous 0.39.0 source development track to the
public release numbering. The existing [v0.0.1 release](https://github.com/ckcameron/kagi-object-store/releases/tag/v0.0.1)
and historical development records remain unchanged. The Releases page is the
authoritative publication record; a checkout with a source version not yet
listed there is a release candidate. See the [changelog](CHANGELOG.md) and
[upgrade requirements](docs/OPERATIONS.md#automatic-metadata-leader-routing).


> [!WARNING]
> Kagi is experimental and not production-ready. See the [implementation status](#implementation-status), [design boundaries](#design-boundaries) and [warranty disclaimer](#warranty-disclaimer) before deploying.

Kagi is a distributed object store written in Rust, with a filesystem namespace,
object-backed block volumes, a durability planner, and an operations console.

> **Licensed under [CC BY-NC-SA 4.0](LICENSE).** Copyright (c) 2026 CK Cameron. Third-party exceptions are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Kagi distributes a deterministic 60-bit keyspace across failure domains in
planner-managed deployments (legacy placement uses 64 bits). It
protects data with replication or erasure coding, commits authoritative metadata
through Raft, and exposes the same storage through object, namespace, and
virtual block interfaces. The `kagi-config` planner models placement and
durability before deployment.

Start with the [Kagi wiki](https://github.com/ckcameron/kagi-object-store/wiki)
for a guided overview, or use the [documentation index](#documentation-index)
for the source-controlled reference.

Kagi divides planned keyspace ranges evenly among storage hosts. The project also includes a Monte Carlo topology planner, CUDA acceleration paths, failure/recovery control, lifecycle and immutability features, post-quantum authenticated internal traffic, and an embedded browser-based operations console.

[![Kagi architecture: client interfaces, leader routing, Raft metadata, distributed fragment storage and planning](docs/visual/architecture.svg)](docs/ARCHITECTURE.md)

[Architecture](docs/ARCHITECTURE.md) · [Try the demo](#one-command-container-demo) · [Planner](docs/MONTECARLO.md) · [Web console](docs/WEB-CONSOLE.md)

### On this page

| | Sections |
|---|---|
| 🟦 Explore | [Live captures](#see-kagi-in-action) · [Acknowledgements](#acknowledgements-and-upstream-projects) · [Current edition](#what-is-in-this-edition) · [Implementation status](#implementation-status) · [Feature inventory](#feature-inventory) |
| 🟩 Design | [SysML and planning](#sysml-architecture-and-planning) · [Configuration and plans](#configuration-and-generated-plans) · [Source layout](#source-layout) · [Design boundaries](#design-boundaries) |
| 🟪 Run | [Binaries](#binaries) · [Helper scripts](#helper-scripts) · [Configuration and commands](#configuration-and-command-documentation) · [Build](#build) · [Container demo](#one-command-container-demo) · [VM lab and Kubernetes](#vm-lab-and-kubernetes-storage) |
| 🟨 Verify | [Validation](#validation) · [Security and performance](#security-validation-and-performance-analysis) · [Documentation index](#documentation-index) · [Warranty](#warranty-disclaimer) · [License](#license) |

### Documentation and wiki map

Use the [source-controlled documentation map](docs/README.md) for all manuals,
API references, security boundaries, test methodology and deployment guides.
The [wiki](https://github.com/ckcameron/kagi-object-store/wiki) covers these same
topics as a guided tour; the reference in the exact checkout is authoritative
for flags, configuration defaults and supported features.

| Topic | Repository reference | Wiki guide |
|---|---|---|
| Get started | [Demo](deploy/demo/README.md) · [Manual pages](docs/man/README.md) | [Getting started](https://github.com/ckcameron/kagi-object-store/wiki/Getting-started) |
| Understand the system | [Architecture](docs/ARCHITECTURE.md) · [Code map](docs/CODEMAP.md) | [Architecture and data protection](https://github.com/ckcameron/kagi-object-store/wiki/Architecture-and-data-protection) |
| Operate the cluster | [Operations](docs/OPERATIONS.md) · [Console](docs/WEB-CONSOLE.md) · [Configuration](docs/CONFIGURATION.md) | [Configuration and operations](https://github.com/ckcameron/kagi-object-store/wiki/Configuration-and-operations) |
| Storage interfaces | [S3 API](docs/S3.md) · [CSI and VM lab](deploy/kubernetes/csi/README.md) | [Storage interfaces and deployment](https://github.com/ckcameron/kagi-object-store/wiki/Storage-interfaces-and-deployment) |
| Plan capacity and resilience | [Monte Carlo](docs/MONTECARLO.md) · [SysML](docs/SYSML.md) | [Planning and SysML](https://github.com/ckcameron/kagi-object-store/wiki/Planning-and-SysML) |
| Security and identity | [Security](docs/SECURITY.md) · [Directory identity](docs/DIRECTORY-IDENTITY.md) | [Security and identity](https://github.com/ckcameron/kagi-object-store/wiki/Security-and-identity) |
| Build, test and contribute | [Testing](docs/TESTING.md) · [Hardware validation](docs/HARDWARE-VALIDATION.md) | [Development and validation](https://github.com/ckcameron/kagi-object-store/wiki/Development-and-validation) |

## See Kagi in action

These short GIFs are captured from actual runs of Kagi 0.39.0 at
[`d20e11a`](https://github.com/ckcameron/kagi-object-store/commit/d20e11a3f1fb11194982f077bc0b39cbe9a0752f).
Playback is condensed; these are disposable labs, not production performance
or physical failure-domain claims. No real data or credentials are shown.

The four original GIFs are embedded directly below for automatic inline playback
(where supported by your viewer). For motion-free viewing, use the
[still-image gallery](docs/media/stills/README.md).

### Configuration and placement planner

![Actual CPU planner run and validated deployment output](docs/media/planner.gif)

[Motion-free planner preview](docs/media/stills/planner-still.png)

The seven-host, 42-disk example is planned with the reduced-confidence CPU
preset; `inspect-plan` then validates the resulting deployment.
[Planner documentation](docs/MONTECARLO.md) · [capture instructions](docs/media/README.md#configuration-and-placement-planner)

### One-command container demo

[Demo command manual](docs/man/kagi-demo.1) · [Detailed lab guide](deploy/demo/README.md)

![Actual CI replay of planning, seven-node quorum, I/O, recovery and cleanup](docs/media/demo.gif)

[Motion-free demo preview](docs/media/stills/demo-still.png)

A condensed replay of the actual
[successful Docker CI job](https://github.com/ckcameron/kagi-object-store/actions/runs/51953200459/job/160629494594):
planner-to-cluster startup, authenticated I/O, repair, degraded quorum,
restoration and teardown. The original timestamps are retained.
[Demo guide](deploy/demo/README.md) · [capture provenance](docs/media/reproduce/demo/README.md)

### Web operations console

[![Refreshed web console on an actual seven-node native lab](docs/media/stills/console-refreshed-overview.png)](docs/WEB-CONSOLE.md#live-console-gallery)

Previous visual theme, captured on the same version of Kagi runtime:

![Live Kagi console tour of all eight tabs](docs/media/console.gif)

[Browse all eight still screenshots](docs/WEB-CONSOLE.md#live-console-gallery)

A live browser tour of the real seven-voter native demo: overview,
performance, cluster management and layout controls, node task queues,
object PUT/GET/DELETE and exploration, bucket lifecycle/retention, logs,
and security/integrity. Object readback was byte-verified; a scrub was
submitted and its task progress observed.
[Web console documentation](docs/WEB-CONSOLE.md) · [capture provenance](docs/media/reproduce/console/README.md)

### Larger cluster benchmark

![Measured native object workload on a modeled twelve-host cluster](docs/media/benchmark.gif)

[Motion-free benchmark preview](docs/media/stills/benchmark-still.png)

A portable optimized CPU release running 12 actual native node processes,
72 directory-backed disks, four modeled sites and twelve racks. The workload
uses concurrent native PUT and GET against multiple voters with verified
SHA-256 readback and logical deletion. Throughput and latency are actual client
wall-clock measurements on **one shared machine**, not hardware or multi-site
performance claims. The initial 4 MiB native PUT attempt failed; the complete
measured replay uses workloads up to 1 MiB.
[Benchmark methodology and reproduction](docs/media/reproduce/benchmark/README.md) ·
[raw measurements](docs/media/reproduce/benchmark/benchmark.json)

## Acknowledgements and upstream projects

I owe a deep debt of gratitude to the engineers, developers, operators and
researchers whose work has shaped how I think about storage systems. Kagi
is a personal project, but it is hardly a solitary intellectual undertaking.
Designing for failures, treating data integrity as a first-class responsibility,
and making complicated systems operable are lessons I have learned from
a remarkable community of people over the years.

My deepest thanks in particular go to the teams and communities at:

| Team or project | Where to explore their work |
| --- | --- |
| **Scality** | [Scality](https://github.com/scality) · [Zenko](https://github.com/scality/Zenko) · [CloudServer](https://github.com/scality/cloudserver) |
| **MinIO** | [MinIO](https://github.com/minio/minio) |
| **OpenDrives** | [OpenDrives](https://opendrives.com/) |
| **Gluster** | [GlusterFS](https://github.com/gluster/glusterfs) |
| **Ceph** | [Ceph](https://github.com/ceph/ceph) |
| **Seagate** | [Seagate CORTX](https://github.com/Seagate/cortx) |
| **Amazon Web Services** | [AWS open-source projects](https://github.com/aws) · [AWS Labs](https://github.com/awslabs) · [AWS-LC](https://github.com/aws/aws-lc) |
| **OpenZFS** | [OpenZFS](https://github.com/openzfs/zfs) |

Thank you, too, to the researchers behind [Raft](https://www.usenix.org/conference/atc14/technical-sessions/presentation/ongaro),
erasure coding and regenerating codes, and to the communities of systems
programmers who publish their research, tests, source code and hard-won
operational knowledge. To everyone who has worked on these projects, including
those fixing the obscure bugs, reviewing patches, writing documentation and
answering difficult questions: you have my sincere appreciation.

These are acknowledgements of inspiration and intellectual debt, not claims
that Kagi incorporates these storage systems' source code or that their
teams endorse, maintain or sponsor Kagi.

### The open-source software Kagi builds upon

I am equally grateful to the maintainers of the actual libraries and tools
used by Kagi. Their work makes it possible for a project like this to exist.

- **Storage, erasure coding and S3:** [reed-solomon-erasure](https://github.com/darrenldl/reed-solomon-erasure), [clay-codes](https://github.com/spool-labs/clay), [s3s](https://github.com/Nugine/s3s).
- **Security, hashing and transport encryption:** [argon2](https://github.com/RustCrypto/password-hashes), [blake3](https://github.com/BLAKE3-team/BLAKE3), [chacha20poly1305](https://github.com/RustCrypto/AEADs), [fips204](https://github.com/integritychain/fips204), [md-5](https://github.com/RustCrypto/hashes), [rustls](https://github.com/rustls/rustls), [tokio-rustls](https://github.com/rustls/tokio-rustls), [quinn](https://github.com/quinn-rs/quinn).
- **Networking, concurrency and HTTP:** [tokio](https://github.com/tokio-rs/tokio), [futures-util](https://github.com/rust-lang/futures-rs), [async-trait](https://github.com/dtolnay/async-trait), [axum](https://github.com/tokio-rs/axum), [axum-server](https://github.com/programatik29/axum-server), [reqwest](https://github.com/seanmonstar/reqwest), [tower-http](https://github.com/tower-rs/tower-http), [rayon](https://github.com/rayon-rs/rayon), [bytes](https://github.com/tokio-rs/bytes).
- **Serialization, configuration and utilities:** [serde](https://github.com/serde-rs/serde), [serde_json](https://github.com/serde-rs/json), [serde-saphyr](https://github.com/bourumir-wyngs/serde-saphyr), [clap](https://github.com/clap-rs/clap), [anyhow](https://github.com/dtolnay/anyhow), [base64](https://github.com/marshallpierce/rust-base64), [hex](https://github.com/KokaKiwi/rust-hex), [percent-encoding](https://github.com/servo/rust-url), [uuid](https://github.com/uuid-rs/uuid), [jiff](https://github.com/BurntSushi/jiff), [rand](https://github.com/rust-random/rand), [rand_chacha](https://github.com/rust-random/rand), [statrs](https://github.com/statrs-dev/statrs).
- **Kernel integration and native build support:** [aya](https://github.com/aya-rs/aya), [aya-ebpf](https://github.com/aya-rs/aya), [libc](https://github.com/rust-lang/libc), [cc](https://github.com/rust-lang/cc-rs).
- **Vendored codec dependencies and test/build support:** [libm](https://github.com/rust-lang/compiler-builtins), [lru](https://github.com/jeromefroe/lru-rs), [parking_lot](https://github.com/Amanieu/parking_lot), [smallvec](https://github.com/servo/rust-smallvec), [spin](https://github.com/mvdnes/spin-rs), [quickcheck](https://github.com/BurntSushi/quickcheck), [criterion](https://github.com/bheisler/criterion.rs), [libfuzzer-sys](https://github.com/rust-fuzz/libfuzzer).

- **Native libraries and platform integrations:** [AWS-LC](https://github.com/aws/aws-lc),
  [ISA-L](https://github.com/intel/isa-l), [AOCL-LibMem](https://github.com/amd/aocl-libmem),
  [oneTBB](https://github.com/uxlfoundation/oneTBB), [CSI](https://github.com/container-storage-interface/spec),
  [gRPC-Go](https://github.com/grpc/grpc-go), and [Protocol Buffers for Go](https://github.com/protocolbuffers/protobuf-go).
- **Incorporated code:** the supplied fileguard-rs code from which the security
  workspace was adapted is acknowledged in [its preserved upstream README](security/FILEGUARD-UPSTREAM.md)
  and [Third-Party Notices](THIRD-PARTY-NOTICES.md). No public repository URL
  was supplied for that archive.

[**Complete upstream repository and dependency credits →**](docs/UPSTREAM-CREDITS.md)
lists every external Rust package/version in the four checked-in Cargo
lockfiles, grouped by upstream repository, plus the explicitly selected
Go, native, deployment, CI and demonstration tools. Each linked package
retains its own license; see [Third-Party Notices](THIRD-PARTY-NOTICES.md).
Thank you to the maintainers and contributors of all of these projects.

## What is in this edition

The security subsystem integrates the supplied fileguard eBPF/LSM code with the distributed
Kagi runtime. It adds configured inode and logical-object allow/deny policies,
bounded asynchronous log/exec/signal side actions, privileged object metadata,
authenticated REST/SSE monitoring, configuration/integrity auditing, and a Security
& Integrity console tab. The planner now reports scientific loss probabilities,
decimal durability percentages and fractional nines without rounding 1e-20 loss to
100% durability. Zero estimated loss remains explicitly unresolved.

See [security policy, build and monitoring](docs/SECURITY-POLICY.md),
[example security configuration](examples/security.example.yaml), and
[validation results and limitations](BUILD-VALIDATION.md). Kernel protection is
opt-in and requires the separate BPF build plus target-kernel validation. See the
[release history](CHANGELOG.md) for earlier changes.

## Implementation status

The inventory below describes the implemented 0.0.2 source tree, but not every item has the same
runtime or validation status. The following boundaries are material:

- **Runtime complete:** replication, Reed-Solomon, product-matrix MSR, CLAY, exact repair,
  deterministic failure-domain placement, Raft metadata/membership, object versioning,
  WORM/retention, fenced GC, snapshots/archive state, filesystem namespace/ACL evaluation,
  sparse block volumes, persistent reservations, the web console, and chunked
  XChaCha20-Poly1305 fragment encryption are wired into runtime paths.
- **Runtime LRC:** the CPU LRC v1 codec persists its scheme/k/m, reconstructs by
  matrix rank and repairs through local helpers. Its geometry is narrower than
  the planner's LRC family; see [runtime LRC](docs/LRC.md).
- **Directory integration:** native NSS user/group resolution supports configured
  LDAP/SSSD/winbind providers and optional AD user/group SIDs. LDAP binds and
  Kerberos authentication remain with the host provider. See
  [directory identities](docs/DIRECTORY-IDENTITY.md). Fibre Channel consumes
  Linux-visible SCSI LUNs; VMware/Hyper-V use external integration helpers.
- **Experimental S3 subset:** a separately authenticated listener implements core
  bucket/object/list/multipart operations over Kagi storage and Raft. It is not
  full AWS S3/IAM conformance; see [supported operations and limits](docs/S3.md).
- **At-rest key generations:** keyring-based rotation preserves legacy reads and
  authenticated chunk range reads. Retiring keys still requires migration of all
  historical versions, snapshots and backups. See [rotation](docs/AT-REST-ROTATION.md).
- **PQ boundary:** internal requests use ML-DSA-87 and the rustls provider prefers hybrid
  post-quantum key exchange, but Kagi does not claim that every certificate signature,
  compatibility transport, or at-rest key-management operation is strictly post-quantum-only.
- **Hardware/kernel validation boundary:** optional GPU/CPU-library and eBPF paths require the
  corresponding hardware, libraries, kernel bindings, and privileges for execution validation.
  A compile/fallback result is not treated as proof that the accelerator or kernel enforcement
  path executed.

See `BUILD-VALIDATION.md` for the validation environment and known execution limitations.

## SysML architecture and planning

The version-controlled SysML v2 model describes system components, deployment
constraints, and requirements. CI checks the model with a pinned syntax checker
and verifies a versioned JSON exchange format. The planner adapter applies the
model's topology minimums and protection family to an existing topology file.
`kagi-config` still calculates placement, feasible geometry, and loss estimates.

See the [SysML workflow](docs/SYSML.md) for commands and validation scope.

## Feature inventory

### Distributed object storage

- Equal host ranges in a shared 60-bit keyspace with deterministic chunk addresses.
- Placement and verification across site, rack, host, disk, and network failure domains.
- Replicated object mode with configurable replication factor and write quorum.
- Immutable object versions with persistent manifests.
- Fragment checksums on write and read.
- Read from surviving replicas/fragments.
- Repair of under-protected objects.
- Object scrub with checksum validation.
- Health-aware placement and recovery decisions.
- Linearizable foreground mutation path backed by committed Raft metadata before acknowledgement.

### Erasure coding and repair

- Reed-Solomon runtime coding.
- [Runtime LRC v1](docs/LRC.md) and a broader set of LRC geometries in the planner.
- Product-matrix MSR runtime coding and exact repair.
- CLAY runtime coding and exact repair.
- CLAY as the default runtime erasure family.
- Configurable `k`, parity count, and repair-helper fan-in.
- CPU implementations for all normal runtime paths.
- Optional CUDA, HIP/ROCm, and OpenCL GF(2^8) matrix acceleration across Reed-Solomon, LRC, MSR, and CLAY encode/reconstruct/repair paths.
- Accelerator-aware exact repair transforms, including CLAY subchunk and MSR projection recovery.
- Adaptive CPU/GPU dispatch with configurable GPU threshold and inflight limit, runtime provider availability, execution counters, and fallback telemetry.
- Bounded matrix caches to prevent unbounded memory growth from large subpacketization.
- Backend fallback behavior that does not change the persisted object format.

### Monte Carlo topology planner

The `kagi-config` binary models a proposed installation before data is placed on it.

- Interactive infrastructure wizard or YAML configuration input.
- Quick-default topology questionnaire.
- Full topology/failure questionnaire.
- Site, rack, host, network, multi-homing, disk, and disk-class modeling.
- Minimum supported deployment validation of six hosts with six disks per host.
- Default 8 TB NVMe assumptions in quick mode.
- Automatic RFC1918 `/24` allocation in quick mode.
- Search across placement salts.
- Search across supported protection geometries.
- Deterministic failure-envelope validation with counterexamples.
- Ordinary Monte Carlo loss estimation.
- Adaptive importance sampling for rare events.
- Jeffreys confidence interval for ordinary Monte Carlo estimates.
- Weighted rare-event uncertainty estimate and effective sample size.
- Continuous-time failure/repair simulation using competing exponential clocks.
- Independent disk/host/rack/site MTTR handling.
- Repair-bandwidth/vulnerability-window estimation.
- Per-policy mixed failure requirements and a hard nominal storage overhead cap.
- Equal host key ranges and a deployment policy the cluster runtime can load.
- Encoded storage estimates for supplied object sizes, including codec padding and copies.
- Generated disk mount names and paths.
- Terminal progress display with phase, current work, simulation rate, elapsed time, best placement, and best EC geometry.
- `--run-mode full|quick30|quick60` presets. Quick modes intentionally trade statistical confidence for shorter runtime classes; the names are not wall-clock guarantees.
- `--mc-backend auto|cpu|cuda|hip|opencl` for Monte Carlo EC-readability scoring.

Example:

```sh
kagi-config \
  --wizard \
  --wizard-config-output kagi.wizard.yaml \
  --output kagi.generated.yaml \
  --run-mode full \
  --mc-backend auto
```

### Failure detection, quarantine, recovery, and rebalance

- Hierarchical resource state for site/rack/host/disk failure domains.
- Heartbeat-driven failure inference.
- Flapping detection.
- Quarantine of unstable resources.
- Minimum stable-uptime re-entry policy.
- Manual health-clear path.
- Object risk scoring.
- Repair prioritization.
- Health-aware fragment replacement.
- Online capacity admission.
- Rebalance support after capacity/topology changes.
- Background maintenance coordination so recovery work does not overwhelm foreground I/O.

### Metadata, consistency, and membership

- Durable Raft metadata state machine.
- Leader election, RequestVote, AppendEntries, majority commit, and ordered application.
- Persistent term/vote/log state.
- Committed placement epoch.
- Object manifests and version history in Raft state.
- Bucket metadata and lifecycle defaults in Raft state.
- Namespace transactions represented as single ordered Raft mutations.
- Snapshot metadata, garbage records, capacity additions, volume maps, and reservation state in the same authoritative metadata plane.
- Joint-consensus membership changes for node/rack/site topology transitions.
- Administrative membership CLI.

### Object versioning, WORM, retention, and garbage collection

- Immutable version history.
- Delete markers.
- Governance retention mode.
- Compliance retention mode.
- Retain-until timestamps.
- Legal holds.
- Governance-bypass control path.
- Bucket-level default WORM policy.
- Bucket versioning setting.
- Raft-fenced garbage collection.
- Grace periods before destructive reclamation.
- Leader-only GC authorization fences, bound to the recorded object, version, fragment, disk, and destination host.
- Deletion rechecks grace, WORM, live versions, multipart references, and snapshot/archive references in applied metadata; an incomplete archive keeps its source pinned.
- Idempotent physical deletion.
- Defense-in-depth checks that prevent reclaiming snapshot-pinned or retention-protected versions.

### Point-in-time snapshots and archival

- Raft-consistent point-in-time namespace snapshots.
- Snapshot object references and retained-delta accounting.
- GC pinning while a point-in-time snapshot depends on source versions.
- Snapshot read path.
- Manual snapshot materialization/archive operation.
- Automatic archive conversion based on changed-byte and changed-ratio thresholds.
- Maintenance-budget integration for snapshot archival.

### Filesystem namespace and ACLs

- Directory objects layered on the object store.
- Parent/child relationships stored in object metadata.
- Reconstructable decentralized filesystem index.
- Bottom-up index reconstruction.
- File and directory object types.
- NFSv4-inspired access-control entries.
- Ordered allow/deny ACL evaluation.
- OWNER@, GROUP@, EVERYONE@ principals.
- Unix UID/GID principals.
- Active Directory SID/group-SID principals.
- Namespace metadata protected by the same storage/consistency substrate as object data.

### Encryption and cluster security

- XChaCha20-Poly1305 protected metadata with BLAKE3-derived subkeys.
- Random 256-bit cluster admission/join key.
- BLAKE3 admission hash in cluster configuration.
- Rustls transport provider using AWS-LC.
- Hybrid X25519 + ML-KEM-capable TLS provider path.
- ML-DSA-87 identities for authenticated internal control traffic.
- Signed request envelopes covering node, key ID, session epoch, sequence, timestamp, nonce, method, path, and body hash.
- Raft-managed trusted PQ key state.
- Key validity windows.
- Key revocation.
- Overlapping keys for rotation.
- Per-peer nonce replay cache.
- Persistent per-peer session epochs.
- Per-session monotonic sequence windows.
- Restart-resistant replay protection.

### Physical storage backends

- NVMe.
- SATA HDD.
- SAS HDD.
- Fibre Channel HDD/LUN support boundary.
- Storage-kind validation.
- Device identity checks using configured serial/WWN/device path information.
- SMART/device discovery integration.
- Rotational-media validation.
- Unknown or mismatched volumes excluded from normal placement until explicitly admitted.

### Virtual block volumes

- Sparse zvol-like logical volumes backed by immutable Kagi objects.
- Raft-owned logical extent maps.
- Configurable logical block size.
- Stable SCSI identity.
- Online volume growth.
- Sparse-hole behavior.
- SCSI UNMAP/TRIM reclamation.
- Range read/write API.
- NBD frontend (`kagi-volume-nbd`).
- Linux NBD attach helper.
- QEMU/KVM SCSI presentation helper.
- Libvirt SCSI XML/configuration helper.
- Hypervisor integration notes for KVM/QEMU, VMware, and Hyper-V.
- Image materialization helper for qcow2/VMDK/VHDX through external `qemu-img` tooling.
- Linux LIO iSCSI export helper.

### SCSI-3 persistent reservations

- PR IN/OUT wire helpers.
- REGISTER.
- RESERVE.
- RELEASE.
- CLEAR.
- PREEMPT/PREEMPT-AND-ABORT model support.
- Supported reservation types including registrants-only and all-registrants variants.
- Stable initiator identity carried through the block frontend.
- Raft-replicated registration/reservation state.
- Reservation conflict enforcement on block I/O.
- Separation between SCSI wire decoding and the replicated reservation policy.

### Background maintenance and QoS

- Background scrub.
- Proactive repair.
- Rebalance.
- Garbage collection.
- Snapshot archival.
- Per-operation enable/disable policy.
- Time-zone-aware maintenance windows.
- Resource quotas.
- Foreground/system priority arbitration.
- Configurable scrub cadence.

### Embedded Kagi operations console

The full cluster daemon exposes a dark, teal/electric-blue web console on each node when enabled.

- Local Argon2id password database.
- Viewer and administrator roles.
- Administrative user bootstrap command.
- Live node/cluster overview.
- System telemetry.
- Object/prefix browser.
- Object manifest inspection.
- Chunk/fragment location and health display.
- Pending operation display.
- Local log console.
- Cluster-wide log aggregation through signed internal endpoints.
- Bucket creation/update.
- Bucket versioning controls.
- Bucket WORM defaults.
- Bounded log-line retention in responses.

Create an administrator:

```sh
kagi-cluster-host \
  --config /etc/kagi/node.yaml \
  web-user-add admin \
  --role admin \
  --password-file /root/kagi-admin.pass
```

### Deployment and operations tooling

- `kagi-install` SSH/bootstrap helper.
- Example host/node/topology YAML.
- Systemd unit for `kagi-host`.
- Standard build/test script.
- LLVM coverage helper.
- Man pages for binaries and operational helpers.
- Architecture, configuration, operations, security, testing, Monte Carlo, code-map, and web-console documentation.

## Binaries

| Binary | Purpose |
| --- | --- |
| `kagi-config` | Topology wizard, durability simulation, EC geometry search, and keyspace plan generation. |
| `kagi-cluster-host` | Full distributed node daemon and administrative CLI. |
| `kagi-host` | Smaller host-local storage daemon/validation endpoint. |
| `kagi-volume-nbd` | NBD frontend for Kagi sparse virtual volumes. |
| `kagi-bench` | Correctness-checked codec benchmark with execution counters. |
| `kagi-run` | Linux launcher for explicit scheduling policy and CPU affinity. |

## Helper scripts

- `scripts/kagi-install`
- `scripts/kagi-volume-attach`
- `scripts/kagi-volume-qemu-scsi`
- `scripts/kagi-volume-libvirt-scsi`
- `scripts/kagi-volume-iscsi-export`
- `scripts/kagi-volume-image`
- `scripts/kagi-volume-hypervisor-notes`
- `scripts/test-all`
- `scripts/coverage`

## Configuration and command documentation

The canonical runtime configuration is [`examples/node-v6.example.yaml`](examples/node-v6.example.yaml).
It is intentionally verbose: every currently supported node/cluster parameter is shown or
explained in-place with units, accepted values, security notes, and applicable defaults.
[`docs/CONFIGURATION.md`](docs/CONFIGURATION.md) contains the corresponding reference tables,
planner configuration, runtime caveats, and queue-control semantics.

Command-line option descriptions are maintained in the Clap declarations themselves so
`--help` and the source documentation stay synchronized. Public runtime configuration types
carry Rustdoc explaining field semantics and defaults; new externally visible options should
not be added without updating both the canonical example and configuration reference.

## Build

Build from the repository root with stable Rust, a C/C++ toolchain, CMake,
and Perl. CUDA, HIP, and OpenCL builds also require their respective SDKs.
See [acceleration](docs/ACCELERATION.md).

```sh
rustup default stable
rustup component add rustfmt clippy
# Full release: all Cargo features, thin LTO, optimized for this host CPU.
scripts/kagi-build
```

The full build requires CUDA, ROCm/HIP and OpenCL development SDKs. The two
container Dockerfiles install the toolchains and runtime libraries automatically.
For a smaller hardware-independent development build, use
`KAGI_BUILD_PROFILE=portable KAGI_CPU_TARGET=portable scripts/kagi-build`.
Bare `cargo build` retains the minimal Cargo default feature set for development
and CI; explicit feature selection remains supported.

```sh
scripts/kagi-build --features cuda
```

## Validation

The standard suite is:

```sh
./scripts/test-all
```

It performs:

```text
cargo fmt --all -- --check
cargo check --all-targets
cargo test --all-targets
cargo clippy --all-targets
```

Set `STRICT=1` to promote default-path Clippy warnings to errors. On Linux the suite also checks, tests, and lints the userspace eBPF loader and the runtime-loaded ISA-L, IPP, and AOCL integrations. CUDA, HIP/ROCm, and OpenCL feature checks are added automatically when their development toolchains are present; physical accelerator execution is verified separately by the `hardware-execution` workflow.

The exact validation status of this packaged edition is recorded in `BUILD-VALIDATION.md`.

## Configuration and generated plans

Typical cluster configuration lives under `/etc/kagi`. The planner emits equal
host key ranges, generated disk mount paths, validated protection policies,
optimizer statistics, and an admission-key hash. Set `planner_output` in each
node's configuration to load the same generated policy. See
[deployment configuration](docs/CONFIGURATION.md#deploying-a-placement-plan).

## Source layout

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | Monte Carlo planner, wizard, optimizer, progress UI, and plan output. |
| `src/cluster.rs` | Distributed data plane, placement, object versions, fragment RPC, encryption, repair, and scrub. |
| `src/erasure.rs` | Reed-Solomon, MSR, CLAY, exact repair, and CPU/CUDA/HIP/OpenCL backends. |
| `src/raftmeta.rs` | Persistent Raft state machine and membership. |
| `src/recovery.rs` | Health, quarantine, risk, recovery, and rebalance decisions. |
| `src/maintenance.rs` | Background maintenance windows and resource arbitration. |
| `src/filesystem.rs` | Namespace/index and ACL model. |
| `src/storage.rs` | Physical device discovery/admission. |
| `src/block.rs` | Sparse volumes and replicated reservation model. |
| `src/scsi_pr.rs` | SCSI persistent-reservation wire helpers. |
| `src/pq.rs` | ML-DSA trust and replay protection. |
| `src/tls.rs` | TLS cryptographic-provider setup. |
| `src/webui.rs` | Local console authentication, telemetry/log helpers, and embedded UI. |
| `src/bin/kagi-cluster-host.rs` | Full runtime composition, routes, controllers, and admin CLI. |
| `src/bin/kagi-host.rs` | Host-local daemon. |
| `src/bin/kagi-volume-nbd.rs` | NBD protocol frontend. |

## Documentation index

| Topic | Reference |
| --- | --- |
| Cluster design and source | [Architecture](docs/ARCHITECTURE.md), [source map](docs/CODEMAP.md) |
| Plan a deployment | [Configuration](docs/CONFIGURATION.md), [Monte Carlo planner](docs/MONTECARLO.md), [SysML](docs/SYSML.md) |
| Run a cluster | [Operations](docs/OPERATIONS.md), [web console](docs/WEB-CONSOLE.md), [VM lab and Kubernetes CSI](deploy/kubernetes/csi/README.md) |
| Storage and identity | [LRC v1](docs/LRC.md), [S3 compatibility](docs/S3.md), [directory identities](docs/DIRECTORY-IDENTITY.md) |
| Security | [Security notes](docs/SECURITY.md), [policy and monitoring](docs/SECURITY-POLICY.md), [at-rest key rotation](docs/AT-REST-ROTATION.md) |
| Tuning | [Acceleration](docs/ACCELERATION.md), [Linux scheduling](docs/SCHEDULING.md) |
| Validation | [Testing and coverage](docs/TESTING.md), [security validation](docs/SECURITY-VALIDATION.md), [hardware execution](docs/HARDWARE-VALIDATION.md), [recorded build evidence](BUILD-VALIDATION.md) |
| Command reference and changes | [Man pages](docs/man/README.md), [release history](CHANGELOG.md) |

## Security validation and performance analysis

The fast local robustness gate is `bash scripts/kagi-security-check quick`. The deep gate adds
RustSec/dependency checks, unsafe-code inventory, Miri, native sanitizers, and short libFuzzer
campaigns; see `docs/SECURITY-VALIDATION.md`. NVIDIA builds can additionally run
`bash scripts/kagi-gpu-sanitize` under Compute Sanitizer.

Kagi 0.0.2 also includes `kagi-bench`, a correctness-checked compute/data-path benchmark that
reports encoding/reconstruction throughput and latency plus actual CPU/GPU dispatch counters.
`bash scripts/kagi-perf-demo` builds for the selected CPU target, writes JSON/text results,
captures Linux `perf stat` counters when available, and runs the Criterion regression suite.

## Design boundaries

> [!IMPORTANT]
> The planner is an engineering durability model, not a mathematical proof of a contractual durability SLA. Rare-event estimates should be calibrated against production failure traces and measured repair throughput before being used for contractual “nines.”

[![Quorum requires a separate majority even if data is reconstructable](docs/visual/quorum.svg)](docs/ARCHITECTURE.md#metadata-consistency)

The repository includes integration boundaries for hypervisors, iSCSI, identity systems, and CUDA. Some of those rely on external operating-system/hypervisor tooling; Kagi keeps authoritative metadata, placement, and reservation state inside the cluster rather than treating those frontends as independent sources of truth.

## Warranty disclaimer

Kagi is provided **AS IS**, with **no warranty whatsoever**, express, implied, statutory, or otherwise. This includes, without limitation, any warranties of **merchantability**, fitness for a particular purpose, title, non-infringement, accuracy, reliability, availability, security, or freedom from defects. To the fullest extent permitted by applicable law, the authors, copyright holders, and contributors disclaim all warranties and make no representation that the software will meet any requirements or operate without interruption, error, data loss, or other failure.

## License

Copyright (c) 2026 CK Cameron. Kagi source code, scripts, configuration examples, and documentation are licensed under the [Creative Commons Attribution-NonCommercial-ShareAlike 4.0 International License](LICENSE). Attribute CK Cameron and Kagi, retain notices, identify modifications, and follow the noncommercial and share-alike terms of the license. The canonical project is https://github.com/ckcameron/kagi-object-store.

The fileguard-derived security workspace and third-party dependencies retain their upstream licenses; see [Third-Party Notices](THIRD-PARTY-NOTICES.md). Generated validation logs are historical evidence, not new license declarations.

## One-command container demo

[![Default one-command demo: build, plan, start, verify and clean](docs/visual/demo-lifecycle.svg)](deploy/demo/README.md)

> [!TIP]
> Start with the portable profile for a smaller CPU-only build. Use `up` to keep the demo running and `down` to remove its own resources.

```sh
python3 scripts/kagi-demo                # full release, start, test, tear down
python3 scripts/kagi-demo --build-profile portable  # smaller CPU-only build
python3 scripts/kagi-demo --engine podman # use native local Podman on Linux
python3 scripts/kagi-demo up             # keep seven-node demo running for inspection
python3 scripts/kagi-demo down           # remove only the demo's resources
```

To instantiate a generated placement layout directly, use
`python3 scripts/kagi-demo --plan kagi.generated.yaml --policy default up`.
For an automatic planner-to-cluster run:
`python3 scripts/kagi-demo --topology deploy/demo/topology.json run`.
The demo uses tiny directory-backed test disks without physical device
provisioning. New demos create an `admin` console user with a fresh random
password stored in the private state directory (printed as a file path). See the [demo guide](deploy/demo/README.md).

## VM lab and Kubernetes storage

An idempotent eight-VM Ubuntu/KVM lab deployment and a Kubernetes CSI driver for Kagi logical volumes are documented in [the VM and Kubernetes storage guide](deploy/kubernetes/csi/README.md). The CSI driver provisions volumes through the Kagi API, uses Raft-backed persistent reservations to fence a volume to one Kubernetes node, and publishes filesystem or raw-block devices through NBD.
