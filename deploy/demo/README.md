<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Disposable Kagi demo

Run a complete, real Kagi cluster on a single workstation, without VMs,
physical disks, root-level mounts, GPUs, or cloud resources. The default is
six containers configured to use CPU execution (the shared image is built with
all Cargo features by default), six directory-backed disks each, a validated
RS(2,4) planner policy, and six Raft voters. Each simulated disk advertises 4 MiB and allocates no disk image;
the directories grow only with actual writes. This is not a filesystem quota.

## Prerequisites

- Linux or macOS with a local, running Docker Engine (28+ recommended) or
  Docker Desktop with Compose v2, and Python 3.9+.
- Internet access for the first image build (Rust dependencies, signed Debian and
  Intel package repositories, and pinned AOCL-LibMem source). The default full
  `linux/amd64` image builds CUDA, HIP and OpenCL code even on a CPU-only host;
  the SDKs require substantially more temporary build-cache space and time than
  the portable profile. Six nodes share one image. Use `--build-profile portable`
  for the smaller CPU-only build (no GPU SDKs).
  Later runs reuse Docker's build cache. Use a host with adequate memory
  for a Rust build and six small processes. Each running container is limited to
  one CPU, 512 MiB RAM and 128 processes (subject to daemon support).
- A local Docker context; not a remote daemon. Rootless/user-namespaced
  Docker installations may need compatible bind-mount UID mapping.

From the repository root:

```sh
python3 scripts/kagi-demo
# Smaller reproducible demonstration without GPU SDKs:
python3 scripts/kagi-demo --build-profile portable
```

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
creates isolated node data directories and a dedicated Docker network,
waits for stable Raft leadership and verifies a real object write, read
(byte-for-byte), logical deletion and subsequent 404. It then removes the
demo containers, network, image tag, key material and data automatically,
including on ordinary failures and Ctrl-C/SIGTERM. The Docker build cache
is deliberately not pruned. No existing Docker project or disk is touched.

For interactive demonstrations:

```sh
python3 scripts/kagi-demo up
python3 scripts/kagi-demo status
python3 scripts/kagi-demo smoke
python3 scripts/kagi-demo down
```

`up` keeps the tested cluster and a sample object running. It prints each
loopback HTTPS endpoint, the leader's web-console URL and the location of
a randomly generated viewer password. The private demo CA is printed as
a path; use it with `curl --cacert` or a browser profile that trusts only that
CA. The script does not change your system trust store. `smoke` performs
another object round trip and delete. `down` is idempotent and removes only
the marked demo project's data. The default state is
`$XDG_STATE_HOME/kagi-demo` or `~/.local/state/kagi-demo`; choose another
new path with `--state-dir PATH` (before the action) for concurrent demos.
If power loss or SIGKILL interrupts the script, rerun `down` for that path.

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

Demo traffic is bound to randomly assigned **127.0.0.1** ports on the Docker
host. The six nodes communicate on a project-scoped bridge; it is not an
air gap. Do not use an untrusted or shared host or open these listeners to
the LAN. The runtime's native user identity headers are not an external
authentication boundary. The certificates are classically signed; hybrid
TLS capability and application ML-DSA identities are not proof of
end-to-end post-quantum security. Use synthetic data only. The launcher
does not mount the Docker socket or any physical disk into a container.

The demo workflow in GitHub Actions exercises actual Compose startup,
object I/O, planner-to-layout deployment, and cleanup. Local Python tests
cover layout generation and cleanup safety without requiring Docker.
