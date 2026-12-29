<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Disposable Kagi demo

[Project home](../../README.md) · [Documentation map](../../docs/README.md) · [Manual page](../../docs/man/kagi-demo.1) · [Prerequisites](#prerequisites) · [Quorum and interactive CLI](#quorum-and-interactive-cli) · [Deploy the planner's actual layout](#deploy-the-planners-actual-layout) · [Safety and validation](#safety-and-validation)

![The default one-command demo builds, plans, starts, verifies and removes isolated demo resources](../../docs/visual/demo-lifecycle.svg)

[Actual CI replay GIF](../../docs/media/demo.gif) · [Motion-free capture](../../docs/media/stills/demo-still.png) · [Capture provenance](../../docs/media/reproduce/demo/README.md)

Run a complete, real Kagi cluster on a single workstation, without VMs,
physical disks, root-level mounts, GPUs, or cloud resources. The default is
seven containers configured to use CPU execution (the shared image is built with
all Cargo features by default), six directory-backed disks each, a validated
RS(2,4) planner policy, and seven Raft voters. Each simulated disk advertises 4 MiB and allocates no disk image;
the directories grow only with actual writes. This is not a filesystem quota.

## Prerequisites

- Python 3.9+, curl with AWS SigV4 support (`curl --help all` lists `--aws-sigv4`), and either local Docker Engine (28+ recommended) / Docker
  Desktop with Compose v2, or native local Podman 4.9+ on Linux (rootless
  supported with cgroup v2, subordinate UID/GID mappings, and bridge DNS).
- Internet access for the first image build (Rust dependencies, signed Debian and
  Intel package repositories, and pinned AOCL-LibMem source). The default full
  `linux/amd64` image builds CUDA, HIP and OpenCL code even on a CPU-only host;
  the SDKs require substantially more temporary build-cache space and time than
  the portable profile. Seven nodes share one image. Use `--build-profile portable`
  for the smaller CPU-only build (no GPU SDKs).
  Later runs reuse the selected engine's build cache. Use a host with adequate memory
  for a Rust build and seven small processes. Each running container is limited to
  one CPU, 512 MiB RAM and 128 processes (subject to daemon support).
- A local engine, not a remote daemon. Docker user-namespaced installations
  may need compatible bind-mount UID mapping. Native rootless Podman uses
  keep-id mappings and private SELinux labels on the disposable directories.

From the repository root:

```sh
python3 scripts/kagi-demo
# Smaller reproducible demonstration without GPU SDKs:
python3 scripts/kagi-demo --build-profile portable
# Bypass Docker-to-Podman compatibility API/buildx entirely:
python3 scripts/kagi-demo --engine podman
```

Engine selection is automatic for a native Podman CLI, a Docker CLI pointed
at a recognized local Podman socket, or a Docker-compatible server identifying
itself as Podman. Explicit `--engine docker` and `--engine podman` overrides are
available for new demos. The ownership marker records the engine so later
status, smoke and down commands use the same engine. Existing markers without
an engine remain Docker demos; remove those using their original engine before
starting a new demo on the same path.

An error such as `unable to upgrade to tcp, received 500` can obscure a
container runtime or networking failure behind Docker's HTTP attach/build
protocol. Native Podman uses Buildah and native run/network commands rather
than Docker buildx, Compose or the Podman API service. If the error persists
with native Podman, its stderr should expose the underlying runtime problem.
For Docker talking to rootless Podman, inspect
`journalctl --user -u podman.service -n 40 --no-pager`; use the system service
journal for a rootful Podman socket, or the Docker daemon journal for Docker.
Do not disable TLS, expose a TCP daemon socket or prune unrelated containers.

Full builds package CUDA/HIP/OpenCL runtime libraries, Intel IPP/oneTBB,
ISA-L and AMD AOCL-LibMem, and perform ELF dependency and startup checks in the
final image. Hardware acceleration itself requires appropriate host drivers,
device access and matching architecture code objects. The demo deliberately
keeps CPU execution and its original unprivileged device-free configuration.
See [acceleration](../../docs/ACCELERATION.md) for full-build prerequisites.

If `crun` itself reports a missing `libtbb.so.12`, repair the **host** runtime,
not the image: on Arch/CachyOS, `sudo pacman -Syu onetbb`, then check
`crun --version` and `ldd "$(command -v crun)"`. On Debian Bookworm/Trixie the
runtime package is `libtbb12`. A healthy OCI runtime must start before the
container libraries are accessible.

The default `run` builds the actual Kagi binaries from the checkout,
runs the CPU planner on the bundled tiny topology, generates fresh cluster
admission, at-rest, ML-DSA-87 and local TLS keys,
creates isolated node data directories and a dedicated engine network,
waits for two consecutive Raft snapshots with a common leader, term and voter membership,
requires the bundled policy's modeled metadata failure budget to pass, and verifies
metadata commit/apply index progress from a real object write, read (byte-for-byte),
logical deletion and subsequent 404. It also checks authenticated S3 object I/O
and unsigned-request rejection. It then removes the
demo containers, network, image tag, key material and data automatically,
including on ordinary failures and Ctrl-C/SIGTERM. The engine build cache
is deliberately not pruned. No existing container project or disk is touched.

For interactive demonstrations:

```sh
python3 scripts/kagi-demo up
python3 scripts/kagi-demo status
python3 scripts/kagi-demo smoke
python3 scripts/kagi-demo down
```

`up` keeps the tested cluster and a sample object running. It prints each
loopback HTTPS endpoint, the leader's web-console URL and the location of
the randomly generated password for the **admin** user (administrator role on every node). The password is stored in the private demo state directory, not printed to logs. Existing viewer-only demos retain their original `demo` login; launch a fresh demo for the new administrator account. The private demo CA is printed as
a path; use it with `curl --cacert` or a browser profile that trusts only that
CA. The script does not change your system trust store. `smoke` performs
another object round trip and delete. `status` reports observed agreement from available voters, not a new committed operation. `down` is idempotent and removes only
the marked demo project's data. The default state is
`$XDG_STATE_HOME/kagi-demo` or `~/.local/state/kagi-demo`; choose another
new path with `--state-dir PATH` (before the action) for concurrent demos.
If power loss or SIGKILL interrupts the script, rerun `down` for that path.

If the console reports **offline / stale**, use `status` to confirm the current
loopback URL and open that URL in a browser that trusts the demo CA. A
401 requires signing in again with the generated console password. A slow
read reports a timeout; a mutation timeout does not prove that the mutation
failed, so inspect its resulting state before retrying. Live event streaming
is optional and its connection status is shown separately on the Security page.

## Quorum and interactive CLI

![Seven configured voters, four needed for a majority; failure-domain isolation is modeled on one machine](../../docs/visual/quorum.svg)

> [!CAUTION]
> The demo models separate failure domains on a single workstation. Container
> count and successful quorum tests do not establish physical multi-site availability.

The bundled topology has seven voting members, each in its own modeled site
and rack, with two modeled network paths. Under the configured concurrent
loss of one site, one rack and one host, at least four voters remain
(the majority of seven). Losing one modeled network path doesn't remove a
dual-path voter. The previous six-voter topology could leave three voters
when four were required, even while a live leader existed. This is a logical
failure-domain calculation, **not** physical fault tolerance on one machine.
The disk/host/rack/site/network budget and RS(2,4) are otherwise unchanged;
the 42 advertised 4 MiB disks are directory-backed, not preallocated images.

The script prints executable native and signed S3 commands with the actual
leader's loopback port and CA path after `up` or `status`. The S3 access and
secret keys are randomly generated for this disposable cluster and stored
together in the owner-only `s3-client.curl` config alongside the TLS settings.
They are scoped to the `kagi-demo` bucket and Unix identity 1000:1000.
After `up`, the bucket already exists. During voter restoration, the smoke test
rechecks Raft agreement and retries only the idempotent bucket-create request on
HTTP 503 (at most three retries within a 30-second budget). Authentication errors,
unrelated conflicts, and failed object operations remain hard failures.
Substitute the S3 endpoint printed by
`status`:

```sh
STATE=${XDG_STATE_HOME:-$HOME/.local/state}/kagi-demo
S3=https://127.0.0.1:PORT
FILE=$(mktemp)
printf 'Hello Kagi\n' > "$FILE"
curl --disable --config "$STATE/s3-client.curl" -T "$FILE" "$S3/kagi-demo/example"
curl --disable --config "$STATE/s3-client.curl" "$S3/kagi-demo/example"
curl --disable --config "$STATE/s3-client.curl" -X DELETE "$S3/kagi-demo/example"
rm -- "$FILE"
# To inspect keys locally (not in CI/shared terminal logs):
cat "$STATE/s3-client.curl"
```

Native API examples are also printed; its Unix identity headers are trusted
local ACL input, **not** authentication, whereas the S3 requests are
cryptographically signed. Neither the generated console password nor the
cluster join keys are S3 credentials. Refresh the leader via `status` after
an election. To test a running disposable cluster while some voters are
stopped, use `python3 scripts/kagi-demo --allow-degraded smoke`. This checks
a stable surviving majority, recovers the retained sample bytes from `up`,
and commits a signed S3 delete marker (using a fresh probe key). It does
not pretend ordinary object PUT can succeed when required placement
destinations are unavailable, nor does it lower the failure budget. The
ordinary smoke and startup checks still require every configured voter. Old demos without an S3 listener keep their original configuration;
tear down and create fresh state to use this version.

## Deploy the planner's actual layout

The bridge between the planner and the demo is the selected **deployment**,
not a second optimizer. Give the script a generated plan:

```sh
kagi-config --config deploy/demo/topology.json --output kagi.generated.yaml
python3 scripts/kagi-demo --plan kagi.generated.yaml --policy default up
python3 scripts/kagi-demo down
```

Or run the planner and launch the result in one invocation:

```sh
python3 scripts/kagi-demo --topology deploy/demo/topology.json run
```

The latter uses the CPU quick30 confidence preset. For research-quality
simulations run `kagi-config` separately with the desired sampling options.
The demo accepts 6–12 hosts with 6–24 disks per host to prevent accidental
large-scale allocations. It imports the selected policy with
`kagi-cluster-host inspect-plan --plan FILE --policy NAME`, which validates
the native placement plan and emits its JSON representation; the runtime
then validates the plan again. Original host/disk IDs, placement salt,
protection geometry, failure-domain labels, network-domain membership
and tolerance budget remain intact. Container DNS aliases replace physical
addresses; the underlying disk paths/device identifiers are deliberately
replaced with tiny directory-backed media, and fresh demo admission keys
replace the planner's original secret. The input plan is not modified.
Physical network domains are modeled labels, not actually independent
networks, and all nodes share one physical machine. The lab demonstrates
functional placement, not production durability, capacity or performance.
The default uses the bundled topology and quick30 planner. For a fast
legacy-placement control, use `--unplanned` (RS(4,2), no validated layout).

The script does **not** provision or format real device paths from the
planner, or configure remote production machines. For those, see
[Operator Guide](../../docs/OPERATIONS.md) and the
[VM lab](../kubernetes/csi/README.md). The VM lab prepares guests but
does not automatically start Kagi.

## Safety and validation

Demo traffic is bound to randomly assigned **127.0.0.1** ports on the container
host. The nodes communicate on a project-scoped bridge; it is not an
air gap. Do not use an untrusted or shared host or open these listeners to
the LAN. The runtime's native user identity headers are not an external
authentication boundary. The certificates are classically signed; hybrid
TLS capability and application ML-DSA identities are not proof of
end-to-end post-quantum security. Use synthetic data only. The launcher
does not mount an engine socket or any physical disk into a container.

The demo workflow in GitHub Actions exercises actual Docker Compose and
native rootless Podman startup, object I/O, planner-to-layout deployment, authenticated administrator access on every node, and
cleanup. Local Python tests cover layout generation, engine selection and
cleanup safety without requiring either engine.
