<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->
# Cluster operations console API

All routes are same-origin, on the node's existing HTTPS console. The console
must be enabled. GET requires a valid console viewer or administrator; POST
requires an administrator, an application/json body, and the corresponding
reserved-resource security policy. Object repair and scrub also recheck the
actual object's policy, including whether its filesystem metadata is privileged.
Mutations execute on the metadata leader. A follower transparently forwards
leader-dependent requests on the server side while keeping the original browser
origin; it does not issue an HTTP redirect carrying browser credentials.
`GET /ui/api/cluster` reports the local node role and cluster summaries. Leader
unavailability can yield HTTP 503. See [leader routing](OPERATIONS.md#automatic-metadata-leader-routing).

| Route | Body | Details |
| --- | --- | --- |
| GET /ui/api/cluster | None | Local Raft state, committed/bootstrapped voter membership, modeled failure-domain protection, configured storage hosts and effective disks, per-node maintenance/task state. |
| POST /ui/api/cluster/membership | `{"action":"add","id":"host-a1"}` or `{"action":"remove","id":"host-a1"}` | Metadata voter change via two joint-consensus commits. Not storage-host installation, evacuation, or deletion. |
| POST /ui/api/cluster/capacity | `{"host":"host-a1","disk":{"id":"disk-extra","capacity_bytes":1048576,"weight":1.0,"storage_kind":"directory"}}` | Add a unique directory disk to an existing reachable host with legacy placement; commit capacity and placement epoch. Logical declared capacity is not a physical quota or a reservation. |
| POST /ui/api/cluster/rebalance | `{}` | Legacy layout only: commit new placement epoch so real background rebalance controller runs a pass. |
| POST /ui/api/cluster/repair | `{"key":"demo/test.txt"}` | Submit an individual existing object to the real repair path, including metadata commit. HTTP 202 returns a task record, not completion. |
| POST /ui/api/cluster/scrub | `{"key":"demo/test.txt"}` | Run a fragment integrity check of an existing object. HTTP 202 returns a task record; invalid/unavailable fragments yield failed status. |

Membership admission is deliberately conservative. Additions are limited to
already-configured HTTPS hosts with an active trusted ML-DSA identity and a
Raft node ID and applied/log indices matching the current leader. Bootstrap
and provision the candidate before admission; the console does not implement
a learner/catch-up installer. Removing the active leader, shrinking below
three voters, changing membership during a joint transition or with
uncommitted log entries, or reducing modeled metadata site/failure-budget
protection is rejected. Both old and new majorities must be confirmed in
caught-up signed-node summaries before the transition; actual commits still
require both Raft majorities. Raft membership changes do not remove data-plane
storage hosts. A removed voter that is offline must not be restarted with a
stale config; reconcile topology and trust for decommissioning. A failed
joint transition can require operator recovery; do not force-remove or retry
blindly just to make a dashboard green.

Plan-backed placement is an explicit validated contract. Capacity additions
and placement epoch controls cannot rewrite it ad hoc. Generate and coordinate
a new validated plan with matching node configurations instead. The console
reports planned-vs-legacy layout capability flags and protection independently
of observed reachability.

## Progress

![Tracked tasks show real queued, running and terminal results; unreachable is not idle](visual/operations-progress.svg)

Each node reports coordinator work from its running process:
`tasks.queued`, `tasks.running` and up to 64 recent completed/failed records.
Task records identify the operation, source, target, queue/start/finish times
and real completed/total units. Rebuild/reconstruction is part of repair,
not a distinct artificial queue. Background scan and rebalance count objects
processed; repair counts one object after a placement commit; garbage
collection counts a version after commit; archive counts a snapshot after
its archive operation returns. A successful repair means the returned placement
was committed, not that all desired failure-domain redundancy is restored.
Check current layout/protection and integrity separately. The queue represents
the coordinating node, not remote fragment RPC work or a durable cluster-wide
job scheduler; recent history resets on daemon restart. Maintenance policies
can interrupt or defer controller passes. Unreachable nodes have null task
state, not an assumed empty queue. Controller outcomes do not fabricate
progress for uninstrumented work.

Manual console submissions are limited to four active tasks per process.
Duplicate matching active repair/scrub requests are rejected. Task object
names are hidden from viewer accounts and on policy denial. A successful
HTTP response to enqueue, and a committed placement epoch, are not proof of
finished storage operations.

Reserved security resources: `@api/v1/raft/status`, `@api/v1/raft/membership`,
`@api/v1/capacity`, the exact host capacity path, and `@api/v1/repair` or
`@api/v1/scrub`. The cluster view uses authenticated, ML-DSA-signed internal
node-summary requests over the configured transport with bounded fanout and
three-second per-peer timeouts.
