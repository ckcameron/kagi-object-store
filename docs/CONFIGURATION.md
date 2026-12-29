<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Configuration Reference

## Runtime node configuration

`examples/node-v6.example.yaml` is the canonical, self-documenting 0.0.2 runtime
configuration. It intentionally includes every field currently deserialized by
`kagi-cluster-host`, including optional fields, accepted values, units, bounds,
security implications, and defaults. Use it as a starting point for a new node and fill in the planned topology and
node-specific credentials.

A field described as **required** has no deserialization default. A section described
as optional may be omitted and its Rust `Default` implementation applies. The most
important defaults are:

| Parameter | Default | Meaning |
| --- | ---: | --- |
| `listen` | `0.0.0.0:7400` | TCP API/web listener |
| `s3` | absent | disabled; see [S3 configuration](S3.md) |
| `s3.max_object_bytes` | 67,108,864 | bound for objects, parts and assembled multipart uploads |
| `planner_output` | absent | generated 60-bit placement plan for new objects |
| `cluster.active_key_id` | null | nonzero key generation for new writes; null selects legacy |
| `cluster.at_rest_keys` | empty map | retained generation roots; see [rotation](AT-REST-ROTATION.md) |
| `cluster.replication` | 3 | replication copies |
| `cluster.write_quorum` | 2 | acknowledgements required |
| `cluster.chunk_replicas` | 1 | copies per encoded fragment |
| `cluster.transport.prefer_quic` | true | prefer QUIC when compiled/configured |
| `cluster.transport.quic_min_bytes` | 65,536 | QUIC selection threshold |
| `cluster.transport.max_frame_bytes` | 268,435,456 | framed body limit |
| `cluster.transport.prefer_rdma` | true | RDMA policy preference; 0.0.2 groundwork only |
| `cluster.transport.rdma_min_bytes` | 262,144 | intended RDMA threshold |
| `cluster.erasure.backend` | `auto` | runtime compute backend |
| `cluster.erasure.scheme` | `clay` | codec for new EC objects |
| `cluster.erasure.data_shards` | 6 | k |
| `cluster.erasure.parity_shards` | 3 | m |
| `cluster.erasure.gpu_threshold_bytes` | 1,048,576 | GPU dispatch threshold |
| `cluster.erasure.max_gpu_inflight` | 32 | GPU concurrency |
| `cluster.erasure.max_matrix_cache_bytes` | 268,435,456 | transform cache ceiling |
| `metadata.election_min_ms` | 1,500 | Raft election lower bound |
| `metadata.election_max_ms` | 3,000 | Raft election upper bound |
| `metadata.heartbeat_ms` | 400 | Raft heartbeat |
| `tls.allow_tls12` | false | TLS 1.3-only unless explicitly relaxed |
| `recovery.heartbeat_ms` | 2,000 | health probe cadence |
| `recovery.suspect_after_ms` | 6,000 | SUSPECT threshold |
| `recovery.down_after_ms` | 15,000 | DOWN threshold |
| `recovery.out_after_ms` | 120,000 | OUT threshold |
| `recovery.repair_interval_ms` | 10,000 | repair cadence |
| `recovery.max_parallel_repairs` | 4 | repair concurrency |
| `recovery.return_probe_successes` | 3 | healthy probes for return |
| `recovery.flap_window_ms` | 300,000 | flap observation window |
| `recovery.flap_transition_threshold` | 4 | quarantine threshold |
| `recovery.minimum_reinclude_uptime_ms` | 600,000 | automatic re-entry uptime |
| `garbage_collection.grace_period_ms` | 86,400,000 | physical deletion grace |
| `garbage_collection.interval_ms` | 30,000 | GC cadence |
| `garbage_collection.max_versions_per_cycle` | 32 | GC work cap |
| `snapshots.check_interval_ms` | 30,000 | snapshot evaluation cadence |
| `snapshots.archive_after_delta_bytes` | 10 GiB | materialization byte trigger |
| `snapshots.archive_after_delta_ratio` | 0.50 | materialization ratio trigger |
| `maintenance.timezone` | `UTC` | schedule timezone |
| `maintenance.scrub_interval_ms` | 300,000 | scrub scheduler cadence |
| `maintenance.quotas.network_mbps` | 100 | background network budget |
| `maintenance.quotas.cpu_percent` | 20 | background CPU budget |
| `maintenance.quotas.memory_mib` | 512 | background memory budget |
| `maintenance.quotas.max_concurrency` | 2 | background operation concurrency |
| `telemetry.enabled` | true | collect node telemetry |
| `telemetry.sample_interval_ms` | 1,000 | sample cadence; clamped 250–60,000 |
| `telemetry.retention_samples` | 3,600 | in-memory samples; clamped 60–86,400 |
| `web_console.enabled` | true | expose console routes |
| `web_console.userdb` | `/etc/kagi/users.yaml` | local console users |
| `web_console.log_path` | `/var/log/kagi/kagi.log` | console log source |
| `web_console.max_log_lines` | 500 | per-request log line ceiling |

The `security` section defaults to no additional kernel or logical-object rules.
The node and security configuration reject unknown fields at deserialization.
Use the example for supported field names.

### Deploying a placement plan

Generate an output file with `kagi-config` and distribute the same file to every
cluster node. In each node YAML, select the policy by name.

```yaml
planner_output:
  path: kagi.generated.yaml
  policy: default
```

Relative paths resolve against the node YAML's directory. Keep `cluster.hosts`
and its endpoints in the node YAML. Its host IDs, disk IDs, sites, and racks must
match the selected policy's deployment. The node loads the generated join-key
hash and verifies it against its configured `join_key_b64`. The plan supplies the
codec, geometry, and copy counts. Omit those fields or match the plan exactly.
Acceleration options such as `cluster.erasure.backend` may still be set for an
EC plan. Mount each configured local device at `data_root/disks/<disk-id>`.
You can also embed the same deployment under `cluster.placement_plan` and
configure the join-key hash separately.

Existing manifests retain their recorded locations. Keep the previous
`cluster.placement_salt` when adding a plan to an existing cluster. Generate and
distribute a new plan and matching node configurations before adding capacity
to a planned deployment.

For exactly two labeled sites, an operator can explicitly set a policy's
`tolerate.sites` to zero. Setup requires typing
`I ACCEPT THAT LOSING A SITE CAN MAKE OBJECTS UNAVAILABLE`. A plan that uses
this exception without the recorded acknowledgment is rejected. Status
commands and the web console display a persistent danger warning while the
exception is active. They also report the sites whose loss can prevent a Raft
majority, and whether Raft retains quorum within the plan's concurrent site,
rack, host, and network failure budget. That check assumes Raft uses the
declared network paths and that metadata storage survives data-disk faults.

### Transport caveats

Setting the node's `tls` section enables native HTTPS on `listen`. The listener
presents the configured server certificate and does not require client
certificates. Internal requests still require the admission key and signed
ML-DSA envelopes. Configure peer endpoints with the final URL because the
internal client stops at HTTP redirects. See [security notes](SECURITY.md).

QUIC requires the `quic` Cargo feature, a peer `quic_endpoint`, and TLS material.
QUIC is TLS 1.3-only and Kagi disables 0-RTT for mutation traffic. HTTPS remains the
fallback. The 0.0.2 `prefer_rdma`, `rdma_min_bytes`, and `rdma_endpoint` fields are
an explicit configuration boundary for RDMA work; they must not be interpreted as
evidence that the running build has a functional RDMA data path.

### Disk IDs

A runtime disk ID names a single directory entry. Use `device_path` to
identify the underlying block device. Capacity records with invalid disk IDs
remain visible through `GET /v1/capacity` and are excluded from active placement.

### Storage queue controls

Disk scheduler/cache changes are runtime administrator operations rather than static
node YAML. `QueueTuning` accepts `scheduler`, `write_cache_enabled`,
`read_cache_enabled`, and `read_ahead_kb`. Unset fields are left unchanged.
`read_ahead_kb` is capped at 1,048,576 KiB. The read-cache switch currently controls
Linux block read-ahead (zero when disabled, the current nonzero value or 128 KiB when
enabled); it is not a vendor drive-cache command. Unsupported sysfs writes fail visibly.


## Monte Carlo topology

```yaml
topology:
  mount_root: /var/lib/kagi/disks
  network_domains:
    - id: la-storage-a
      cidr: 10.20.0.0/24
      site: la
      rack: null
    - id: la-r01-storage-b
      cidr: 10.20.10.0/24
      site: la
      rack: la-r01

  disk_classes:
    - name: nvme
      media: nvme
      annual_failure_probability: 0.008
      default_capacity_bytes: 7681501126656
      default_weight: 1.0
    - name: sas-hdd
      media: sas_hdd
      annual_failure_probability: 0.02
      default_capacity_bytes: 18000000000000
      default_weight: 1.0

  hosts:
    - name: la-r01-host-01
      site: la
      rack: la-r01
      networks: [la-storage-a, la-r01-storage-b]
      addresses: [10.20.0.11, 10.20.10.11]

  disks:
    - id: la-r01-host-01-sas-hdd-01
      host: la-r01-host-01
      site: la
      rack: la-r01
      class: sas-hdd
      ordinal: 1
      mount_name: la-r01-host-01-sas-hdd-01
      path: /var/lib/kagi/disks/la-r01-host-01-sas-hdd-01
      device_path: /dev/disk/by-id/wwn-0x5000...
      capacity_bytes: 18000000000000
      weight: 1.0
```

Older configuration files containing only `topology.disks` continue to deserialize. Missing host records are inferred. Missing class/ordinal/mount-name fields are normalized before simulation.

## Failure model

```yaml
failure_model:
  disk_annual_probability: 0.01
  host_annual_probability: 0.002
  rack_annual_probability: 0.0005
  site_annual_probability: 0.0001
  network_annual_probability: 0.001
  importance_bias: 8.0
  correlated_events:
    - probability: 0.0001
      domain: rack
      count_min: 1
      count_max: 2
```

## Repair model

```yaml
repair_model:
  disk_mttr_hours: 24
  host_mttr_hours: 4
  rack_mttr_hours: 4
  site_mttr_hours: 24
  network_mttr_hours: 1
  repair_bandwidth_bytes_per_sec: 1000000000
```

## Policy example

```yaml
policies:
  bulk:
    protection:
      type: lrc
      k: 12
      local_groups: 3
      local_parity: 1
      global_parity: 3
    locality:
      site: spread
      rack: spread
      max_fragments_per_host: 1
      max_fragments_per_disk: 1
    tolerate:
      disks: 3
      hosts: 2
      racks: 1
      sites: 0
      networks: 1
```

## Topology minimums

The planner requires at least six hosts and at least six disks on every host. Configuration-file inputs are checked with the same validator used for wizard output.

Hosts and disks require site and rack labels, and the topology needs at least two
racks. The planner requires tolerance of at least one disk, one host, and one
rack. It also requires one site when there are multiple sites, subject to the
two-site exception above. A network tolerance applies where there are multiple
configured network domains. The planner tests the configured failures
concurrently.

## Automatic EC geometry search

Set `optimize.auto_geometry: true` to compare Reed-Solomon, LRC, MSR, and CLAY
and replace the seed `protection` with the lowest-loss feasible geometry. Supply
`optimize.replication_copies` to include whole-object replication in that
comparison. A fixed protection policy is checked against the same mixed failure
requirements and overhead ceiling.

```yaml
policies:
  bulk:
    protection:
      type: reed_solomon
      k: 4
      m: 2
    locality:
      site: spread
      rack: spread
      max_fragments_per_host: 1
      max_fragments_per_disk: 1
    tolerate:
      disks: 2
      hosts: 2
      racks: 2
      sites: 2
      networks: 2
    optimize:
      auto_geometry: true
      max_total_fragments: 32
      min_data_fragments: 2
      # max_data_fragments may be supplied to narrow the search.
```

Supported planner `protection.type` values are `replication`, `reed_solomon`, `lrc`, `msr`, and `clay`. The runtime [LRC v1 layout](LRC.md) uses one local parity shard per group and one global parity shard. Use `chunk_replicas` for the number of physical copies of each encoded chunk and `optimize.max_storage_overhead` to limit the automatic geometry search.

The automatic search is bounded by both the configured search ceiling and the actual number of fragments that can be placed under `max_fragments_per_host` and `max_fragments_per_disk`.

## Quick-wizard defaults

Quick mode uses:

```text
mount_root: /var/lib/kagi/disks
media: nvme
capacity per disk: 8,000,000,000,000 bytes
weight: 1.0
network pool: two paths per host on distinct sequential /24s from 10.0.0.0/8
disk annual failure probability: 0.01
host annual failure probability: 0.002
rack annual failure probability: 0.0005
site annual failure probability: 0.0001
network annual failure probability: 0.001
```

Use `--mount-root` to change the quick-mode mount root without entering the full wizard.


## Runtime erasure configuration

New EC configurations default to CLAY. The recommended baseline is:

```yaml
cluster:
  erasure:
    backend: auto
    scheme: clay
    data_shards: 6
    parity_shards: 3
    repair_helpers: 8
    gpu_threshold_bytes: 1048576
    max_gpu_inflight: 32
    max_matrix_cache_bytes: 268435456
```

`scheme` accepts `clay`, `msr`, `reed_solomon`, or `lrc`. CLAY requires
`k + 1 <= d <= k + m - 1`. Omitting `repair_helpers` selects `d = k + m - 1`.
Product-matrix MSR requires `d = 2k - 2` and therefore `n >= 2k - 1`.
[LRC v1](LRC.md) derives local repair groups from `k` and `m` and rejects a
`repair_helpers` override. Old manifests without `erasure_scheme` read as Reed-Solomon.

## Monte Carlo display options

The live simulation display is controlled by CLI rather than YAML because it changes operator presentation, not placement semantics:

- `--no-progress` disables terminal rendering;
- `--progress-interval-ms N` changes refresh cadence (default 150 ms; clamped to 50–2000 ms).

The display is also disabled automatically when stderr is not a TTY. These options do not affect RNG seeds, failure models, placement results, or output YAML.

## Kagi web console

Node configuration supports:

```yaml
web_console:
  enabled: true
  userdb: /etc/kagi/users.yaml
  log_path: /var/log/kagi/kagi.log
  max_log_lines: 500
```

The user database is local to each node by design; operators can provision the same user set to all nodes or use distinct node-local credentials. Cluster data shown in the console is fetched node-to-node through signed internal Kagi requests, not by forwarding browser credentials.

Bucket records are replicated Raft metadata and contain `name`, `created_at_unix_ms`, `versioning`, `tags`, and `default_worm` (`mode`, `retain_until_unix_ms`, `legal_hold`).


## Security and monitoring

See [security policy and monitoring](SECURITY-POLICY.md) for node YAML rules, the
optional BPF build, privileged metadata, authenticated REST/SSE endpoints, the
audit CLI and deployment boundaries.

## Runtime integration

See [directory identity resolution](DIRECTORY-IDENTITY.md) for native lookup
and S3 `directory_user` mapping. Distribute a new [at-rest key generation](AT-REST-ROTATION.md)
to every node before activating it. The daemon validates the keyring at startup.
With `scsi-target`, administrator-authenticated `POST /v1/volumes/:id/pr/cdb`
accepts `{cdb: [bytes], parameters: [bytes], initiator: string}` and dispatches PR
IN/OUT through the existing replicated reservation state. This is a target bridge,
not a native iSCSI/FC target daemon.

Garbage collection checks `grace_period_ms` eligibility again at deletion time,
using the destination's applied metadata and clock. A committed, nonzero fence
must identify the exact recorded replica. Retained live versions, active multipart
parts, legal holds and snapshot/archive references prevent deletion. An archived
snapshot entry without an archive manifest continues pinning its source. A
lagging follower or clock can defer deletion; retries do not bypass these checks.
No additional configuration is required for these receiver-side safeguards.
