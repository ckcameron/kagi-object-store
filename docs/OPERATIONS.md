<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Operator Guide

## Planning a cluster

Run the [planner](MONTECARLO.md) with the wizard or a topology file. The
repository includes a topology to use as a starting point:

```sh
kagi-config --config examples/montecarlo-topology.yaml --output kagi.generated.yaml
```

Review `optimizer`, `policies`, and `keyspace.disks` before provisioning. Keep
the planned disk IDs, mount paths, and slot ranges stable during deployment.

## Instantiate a test layout

To turn a selected `kagi-config` deployment directly into a disposable local
cluster, run `python3 scripts/kagi-demo --plan kagi.generated.yaml --policy default up`.
This generates per-node configs, TLS/ML-DSA identities and directory-backed
storage using the validated plan; it does not reuse production credentials
or touch the planner's physical devices. See the [demo guide](../deploy/demo/README.md).

## Preparing disks

Create/mount each physical device at the generated `path`. Use stable `/dev/disk/by-id` or multipath names in `device_path` rather than transient kernel names where practical. The runtime probes configured serial/WWN/transport information before admitting media for placement.

## Installing nodes

[`kagi-install`](man/kagi-install.1) creates local bootstrap files and can
configure additional hosts over SSH. Its generated one-host, one-disk YAML is
a starting point. Complete the configuration using the planned topology,
the [node example](../examples/node-v6.example.yaml), and the
[configuration reference](CONFIGURATION.md) before starting the cluster daemon.
Each node needs its own ML-DSA identity and persistent replay/session state.
Keep shared cluster admission credentials private.

Use the daemon's local audit and status commands to inspect the node:

```sh
kagi-cluster-host --config /etc/kagi/node.yaml audit
kagi-cluster-host --config /etc/kagi/node.yaml status
```

## Expanding capacity

Add a disk using the `POST /v1/capacity/:host` capacity endpoint. The leader validates the device, commits topology/placement epoch state, then background rebalance copies data to new destinations before committing updated manifests and removing superseded replicas. Rebalance obeys maintenance QoS unless durability repair makes the work system-necessary.

## Maintenance

Configure maintenance windows and quotas for scrub, proactive repair/rebalance, GC, and snapshot archival. Foreground REST and block-volume operations take priority. System-necessary repair can bypass ordinary maintenance restrictions.

## Snapshots and archival

List and create snapshots with `/v1/snapshots`. A snapshot pins immutable object
versions. Automatic materialization follows the configured snapshot thresholds.
Use `POST /v1/snapshots/:id/archive` to request archival explicitly. Keep keys
for archived or retained versions available during [key rotation](AT-REST-ROTATION.md).

## Block volumes

Use object-backed volumes as sparse logical SCSI disks. For KVM/QEMU prefer virtio-scsi. VMware guests should see PVSCSI-backed LUNs, and Hyper-V guests synthetic SCSI. SCSI-3 PR state lives in Raft. A SCSI target integration needs to route guest
reservation CDBs to the Kagi PR implementation. The
[VM lab and CSI guide](../deploy/kubernetes/csi/README.md) covers KVM test guests
and single-node Kubernetes filesystem or raw-block publishing over NBD.


## CLAY/MSR recovery

Single-chunk CLAY/MSR failures use exact repair. CLAY reads only required subchunks from each selected helper; product-matrix MSR computes one repair projection per helper on the helper node. With CUDA enabled, the heavy GF(256) transforms are GPU-dispatched above the configured threshold. Final repaired chunks are checksum-verified before placement metadata is updated. Multiple logical-chunk failures use full MDS reconstruction.


## Security and monitoring

See [security policy and monitoring](SECURITY-POLICY.md) for node YAML rules, the
optional BPF build, privileged metadata, authenticated REST/SSE endpoints, the
audit CLI and deployment boundaries.

## Web console: cluster membership and node tasks

![Tracked operations progress with explicit unknown and unreachable states](visual/operations-progress.svg)

Open the TLS web console at `/ui` on any configured node. Leader-dependent
changes are forwarded to the current metadata leader.
The **Cluster management** page separates the Raft voting roster and live
commit index from the planner's modeled metadata-quorum failure budget.
A responsive HTTP summary is evidence of reachability, not necessarily
of a live consensus vote. The console never treats fragment recovery as
proof of metadata quorum.

- **Metadata membership:** promote an already provisioned, configured and
  trusted node or remove a metadata voter through the real Raft membership
  transition. This does not create a server, add a physical storage host,
  format disks, or drain/decommission data. The leader validates membership
  and the failure budget and refuses unsafe changes. Requests are routed
  server-side; the browser does not forward credentials to another origin.
- **Storage layout:** add a directory-backed disk with an explicit positive
  capacity and placement weight for the legacy placement method. The leader
  commits capacity/placement updates and schedules a background rebalance.
  A planner-managed deployment cannot be edited piecemeal in the console:
  generate and validate a replacement placement plan, and coordinate node
  configurations before applying anything. Physical media admission remains
  an operator-controlled action.
- **Maintenance:** request repair or integrity scrub for an object key. A repair
  reconstructs missing or corrupt fragments; a scrub verifies integrity.
  The legacy layout also offers an explicit rebalance request. Requests enter
  the runtime's existing maintenance machinery, not a simulated frontend queue.
- **Node tasks:** select any configured node to see its tracked queued/running
  tasks, observed units completed, and recent terminal results. Unknown totals
  are displayed as unknown, and unreachable nodes are distinguished from idle
  nodes. Rebuild work is represented by the runtime's repair operation.

All changes require the console's administrator role. Viewing summaries does
not automatically confer write authorization. Work must still pass runtime
validation, and leader elections or joint membership transitions may require
waiting for the current leader to become available. Do not expose a demo's
loopback listeners or
generated credentials to an untrusted network.

## Automatic metadata leader routing

Clients can send native REST object/namespace/volume/metadata requests,
authenticated console operations, and S3 requests to any configured node. A
follower forwards one request to its currently known configured Raft leader and
streams the leader's response back at the original origin. This is transparent
server-side routing, not a 307 redirect: browser Basic credentials are not sent
to a different public origin, and S3 SigV4 retains its original signed Host,
method, path, query and body. The leader runs the ordinary authentication,
authorization, ACL, WORM and commit checks. Native metadata reads additionally
confirm a quorum through the existing Raft read barrier; the S3 adapter already
does this.

Node health, Raft status, telemetry, maintenance/status, decentralized filesystem
index, local disk controls, monitoring and internal RPCs continue to refer to
the receiving node. Cluster console status still shows the local role and known
leader; authenticated changes are accepted from follower consoles.

The Raft read fence first ensures that the elected term has a committed
entry (a no-op is lazily proposed if needed). It then verifies the current
committed prefix rather than an unrelated uncommitted log tail, requires the
current voting quorum (both majorities during joint consensus), and confirms
local state application and unchanged leadership/membership. An unavailable
committed prefix fails closed; Raft log compaction into snapshots is not
implemented here. The disposable demo may reobserve Raft agreement and retry
a side-effect-free read on transient 503, but still checks matching object
bytes through both leader and follower and never replays maintenance jobs.

> [!WARNING]
> **Upgrade requirement:** the no-op is a new persisted Raft command variant.
> New binaries can read older metadata/logs, but old binaries cannot interpret
> a new no-op log entry. Stop and upgrade **all** metadata voters to the same
> version before operating a cluster with this feature. Mixed-version rolling
> upgrade/downgrade is not supported by this change.

The forwarding destination is selected from configured host endpoints, not
client headers or untrusted redirect URLs. Production forwarding verifies TLS
against the configured cluster CA; loopback HTTP is only available for a
TLS-disabled development node. A follower never injects its own cluster join
credential. The S3 listener port is assumed homogeneous across nodes unless
`s3.peer_endpoints` explicitly maps a configured voter ID to an advertised
same-host origin, e.g.:

```yaml
s3:
  listen: "0.0.0.0:7500"
  peer_endpoints:
    host-b1: "https://host-b1.example.net:17500"
  # Keep existing max_object_bytes and credentials settings.
```

Every S3-serving voter must configure its listener and equivalent access-key
permissions; console admin/viewer credentials must likewise be provisioned
consistently on nodes. The receiving follower forwards only one hop. No known
leader, an election, a stale route into another follower, a failed quorum
barrier, or an unreachable leader returns 503 with Retry-After. Client-side
retry is appropriate after checking whether a potentially non-idempotent write
committed; the server does not replay a request with an uncertain outcome.
A 503 with `x-kagi-request-admission: rejected` means the router or native
DELETE handler definitively declined the operation before admission. A 503
without that header does **not** establish that a mutation failed to commit.
The disposable demo re-observes Raft agreement after maintenance, retries only
safe reads or definitively unadmitted DELETEs, and reconciles an ambiguous
DELETE by checking the unique object's committed metadata (not just a data
read that could fail because fragments are unavailable).

Forwarding has a 3-second connect timeout, 120-second request deadline and
16 concurrent slots per node; native and console transfer limits are enforced
and S3 wire bodies have bounded framing overhead on top of the configured
decoded size. The receiver rejects paths that cannot be represented without URL
normalization and advertised HTTP request trailers (S3 aws-chunked framing is
preserved as the body). Local-node RPCs cannot enter a forwarding loop.
