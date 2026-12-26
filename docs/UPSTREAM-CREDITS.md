<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Upstream repository credits

Deep thanks to the maintainers of these projects. This index complements the [acknowledgements](../README.md#acknowledgements-and-upstream-projects) and [Third-Party Notices](../THIRD-PARTY-NOTICES.md).

## External libraries, interfaces and development tools

The following links identify upstream projects explicitly selected in Kagi's
source, manifests, CI, container build and reproduction instructions.
They are not a claim that every platform integration is installed or that all
features execute on every system.

| Component | Upstream source |
| --- | --- |
| CSI protocol and generated Go bindings | [container-storage-interface/spec](https://github.com/container-storage-interface/spec) |
| gRPC for Go | [grpc/grpc-go](https://github.com/grpc/grpc-go) |
| Protocol Buffers for Go | [protocolbuffers/protobuf-go](https://github.com/protocolbuffers/protobuf-go) |
| Go indirect modules declared in go.mod | [net](https://go.googlesource.com/net), [sys](https://go.googlesource.com/sys), [text](https://go.googlesource.com/text), [go-genproto](https://github.com/googleapis/go-genproto) |
| Kubernetes and deployed CSI sidecars | [Kubernetes](https://github.com/kubernetes/kubernetes), [external-attacher](https://github.com/kubernetes-csi/external-attacher), [external-provisioner](https://github.com/kubernetes-csi/external-provisioner), [node-driver-registrar](https://github.com/kubernetes-csi/node-driver-registrar) |
| Linux kernel and eBPF | [Linux](https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git), [Aya](https://github.com/aya-rs/aya), [bpf-linker](https://github.com/aya-rs/bpf-linker) |
| Supplied fileguard-rs source archive | [Preserved upstream README](../security/FILEGUARD-UPSTREAM.md); no public source URL supplied |
| Native cryptography | [AWS-LC](https://github.com/aws/aws-lc), [aws-lc-rs](https://github.com/aws/aws-lc-rs), [OpenSSL](https://github.com/openssl/openssl), [BLAKE3/b3sum](https://github.com/BLAKE3-team/BLAKE3) |
| Native acceleration | [Intel ISA-L](https://github.com/intel/isa-l), [oneTBB](https://github.com/uxlfoundation/oneTBB), [AMD AOCL-LibMem](https://github.com/amd/aocl-libmem), [ROCm HIP](https://github.com/ROCm/HIP), [ROCm CLR](https://github.com/ROCm/clr), [OpenCL Headers](https://github.com/KhronosGroup/OpenCL-Headers), [OpenCL ICD Loader](https://github.com/KhronosGroup/OpenCL-ICD-Loader), [Mesa/Rusticl](https://gitlab.freedesktop.org/mesa/mesa) |
| Separately licensed vendor SDKs | [NVIDIA CUDA](https://developer.nvidia.com/cuda-toolkit), [Intel IPP](https://www.intel.com/content/www/us/en/developer/tools/oneapi/ipp.html) (not represented as fully open-source repositories) |
| Container deployment | [Moby](https://github.com/moby/moby), [Docker CLI](https://github.com/docker/cli), [Docker Compose](https://github.com/docker/compose), [Podman](https://github.com/podman-container-tools/podman) |
| Virtual machines and block-volume helpers | [QEMU](https://gitlab.com/qemu-project/qemu), [libvirt](https://gitlab.com/libvirt/libvirt), [virt-manager/virt-install](https://github.com/virt-manager/virt-manager), [NBD](https://github.com/NetworkBlockDevice/nbd), [targetcli-fb](https://github.com/open-iscsi/targetcli-fb), [OpenSSH](https://github.com/openssh/openssh-portable) |
| Disk discovery and telemetry | [smartmontools](https://github.com/smartmontools/smartmontools), [util-linux](https://github.com/util-linux/util-linux), [Linux perf](https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git/tree/tools/perf) |
| Language and build environments | [Rust](https://github.com/rust-lang/rust), [Cargo](https://github.com/rust-lang/cargo), [rustup](https://github.com/rust-lang/rustup), [Go](https://github.com/golang/go), [CPython](https://github.com/python/cpython), [Node.js](https://github.com/nodejs/node), [CMake](https://github.com/Kitware/CMake), [Debian](https://salsa.debian.org/) |
| Rust security and development tools | [RustSec/cargo-audit](https://github.com/rustsec/rustsec), [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), [cargo-geiger](https://github.com/geiger-rs/cargo-geiger), [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz), [Miri](https://github.com/rust-lang/miri), [Clippy](https://github.com/rust-lang/rust-clippy), [rustfmt](https://github.com/rust-lang/rustfmt), [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov), [LLVM/libFuzzer and sanitizers](https://github.com/llvm/llvm-project) |
| SysML and configuration tooling | [sysml2](https://github.com/iancleary/sysml2), [PyYAML](https://github.com/yaml/pyyaml), [python-jsonschema](https://github.com/python-jsonschema/jsonschema) |
| Demo media reproduction | [Pillow](https://github.com/python-pillow/Pillow), [pyte](https://github.com/selectel/pyte), [Playwright for Python](https://github.com/microsoft/playwright-python), [Chromium](https://chromium.googlesource.com/chromium/src), [DejaVu fonts](https://github.com/dejavu-fonts/dejavu-fonts) |
| Hosted CI actions | [checkout](https://github.com/actions/checkout), [setup-python](https://github.com/actions/setup-python), [setup-go](https://github.com/actions/setup-go), [upload-artifact](https://github.com/actions/upload-artifact), [rust-toolchain](https://github.com/dtolnay/rust-toolchain) |

Each of these projects has its own copyright, licensing and notice
requirements. See [Third-Party Notices](../THIRD-PARTY-NOTICES.md) and the
upstream distributions. This is a credit and source-discovery index, not an
SBOM or a substitute for legally required redistribution notices. OS packages,
toolchains, separately installed tools and container images resolve their own
dependency graphs; those vary by platform and are not represented by Kagi's
four Cargo lockfiles.

## Rust dependency source index

At this revision, the four checked-in lockfiles ([main](../Cargo.lock), [fuzz](../fuzz/Cargo.lock), [security](../security/Cargo.lock), [vendored codec](../vendor/reed-solomon-erasure/Cargo.lock)) contain **379 distinct package/version/source combinations**: 369 registry releases, five pinned git packages, one locally patched vendored codec and four Kagi-local packages. Each of the 375 external package/version/source combinations is credited below across 210 normalized upstream source URLs.

Source links were extracted from the published package manifests after the archive SHA-256 was compared with the Cargo lock checksum, from the pinned git source in the lockfiles, or from the locally vendored codec manifest. GitHub subdirectory and .git URLs are grouped at repository root; URLs are as declared by upstream packages, rather than a claim that every historical repository remains maintained. Versions listed can differ by workspace; both direct and transitive packages are included (including target-specific, optional, build and development dependencies). Kagi-local packages are not external projects.

| Upstream source | Locked crate versions |
| --- | --- |
| [actix/actix-net](https://github.com/actix/actix-net) | `bytestring` (1.5.1) |
| [Actyx/sync_wrapper](https://github.com/Actyx/sync_wrapper) | `sync_wrapper` (1.0.2) |
| [alacritty/vte](https://github.com/alacritty/vte) | `utf8parse` (0.2.2) |
| [Amanieu/parking_lot](https://github.com/Amanieu/parking_lot) | `lock_api` (0.4.14); `parking_lot` (0.12.5); `parking_lot_core` (0.9.12) |
| [andrewhickman/fs-err](https://github.com/andrewhickman/fs-err) | `fs-err` (3.3.1, 3.3.2) |
| [andylokandy/arraydeque](https://github.com/andylokandy/arraydeque) | `arraydeque` (0.5.1) |
| [awesomized/crc-fast-rust](https://github.com/awesomized/crc-fast-rust) | `crc-fast` (1.10.0) |
| [aws/aws-lc-rs](https://github.com/aws/aws-lc-rs) | `aws-lc-rs` (1.18.1); `aws-lc-sys` (0.45.0) |
| [aya-rs/aya](https://github.com/aya-rs/aya) | `aya` (0.14.0); `aya-build` (0.2.0); `aya-ebpf` (0.2.1); `aya-ebpf-bindings` (0.2.0); `aya-ebpf-cty` (0.3.0); `aya-ebpf-macros` (0.2.0); `aya-obj` (0.3.0) |
| [bheisler/criterion.rs](https://github.com/bheisler/criterion.rs) | `criterion` (0.5.1); `criterion-plot` (0.5.0) |
| [bheisler/TinyTemplate](https://github.com/bheisler/TinyTemplate) | `tinytemplate` (1.2.1) |
| [bitflags/bitflags](https://github.com/bitflags/bitflags) | `bitflags` (1.3.2, 2.13.2) |
| [BLAKE3-team/BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | `blake3` (1.8.7) |
| [bluss/arrayvec](https://github.com/bluss/arrayvec) | `arrayvec` (0.7.8) |
| [bluss/scopeguard](https://github.com/bluss/scopeguard) | `scopeguard` (1.2.0) |
| [bourumir-wyngs/granit-parser](https://github.com/bourumir-wyngs/granit-parser) | `granit-parser` (1.3.0) |
| [bourumir-wyngs/serde-saphyr](https://github.com/bourumir-wyngs/serde-saphyr) | `serde-saphyr` (1.3.0) |
| [brendanzab/approx](https://github.com/brendanzab/approx) | `approx` (0.5.1) |
| [briansmith/ring](https://github.com/briansmith/ring) | `ring` (0.17.14) |
| [briansmith/untrusted](https://github.com/briansmith/untrusted) | `untrusted` (0.9.0) |
| [BurntSushi/aho-corasick](https://github.com/BurntSushi/aho-corasick) | `aho-corasick` (1.1.5) |
| [BurntSushi/encoding_rs_io](https://github.com/BurntSushi/encoding_rs_io) | `encoding_rs_io` (0.1.8) |
| [BurntSushi/jiff](https://github.com/BurntSushi/jiff) | `jiff` (0.2.37, 0.2.38); `jiff-core` (0.1.1); `jiff-static` (0.2.37, 0.2.38); `jiff-tzdb` (0.1.8, 0.1.9); `jiff-tzdb-platform` (0.1.3) |
| [BurntSushi/memchr](https://github.com/BurntSushi/memchr) | `memchr` (2.8.3) |
| [BurntSushi/quickcheck](https://github.com/BurntSushi/quickcheck) | `quickcheck` (0.9.2) |
| [BurntSushi/same-file](https://github.com/BurntSushi/same-file) | `same-file` (1.0.6) |
| [BurntSushi/walkdir](https://github.com/BurntSushi/walkdir) | `walkdir` (2.5.0) |
| [BurntSushi/winapi-util](https://github.com/BurntSushi/winapi-util) | `winapi-util` (0.1.11) |
| [bytecodealliance/wasi](https://github.com/bytecodealliance/wasi) | `wasi` (0.11.1+wasi-snapshot-preview1, 0.9.0+wasi-snapshot-preview1) |
| [camino-rs/camino](https://github.com/camino-rs/camino) | `camino` (1.2.6) |
| [cesarb/constant_time_eq](https://github.com/cesarb/constant_time_eq) | `constant_time_eq` (0.4.2) |
| [clap-rs/clap](https://github.com/clap-rs/clap) | `clap` (4.6.7); `clap_builder` (4.6.7); `clap_derive` (4.6.7); `clap_lex` (1.1.1) |
| [comex/rust-shlex](https://github.com/comex/rust-shlex) | `shlex` (2.0.1) |
| [crossbeam-rs/crossbeam](https://github.com/crossbeam-rs/crossbeam) | `crossbeam-deque` (0.8.8); `crossbeam-epoch` (0.9.21); `crossbeam-utils` (0.8.23) |
| [cryptocorrosion/cryptocorrosion](https://github.com/cryptocorrosion/cryptocorrosion) | `ppv-lite86` (0.2.21) |
| [cuviper/autocfg](https://github.com/cuviper/autocfg) | `autocfg` (1.5.1) |
| [dalek-cryptography/subtle](https://github.com/dalek-cryptography/subtle) | `subtle` (2.6.1) |
| [darrenldl/reed-solomon-erasure](https://github.com/darrenldl/reed-solomon-erasure) | `reed-solomon-erasure` (6.0.0) |
| [daxpedda/web-time](https://github.com/daxpedda/web-time) | `web-time` (1.1.0) |
| [djc/rustc-version-rs](https://github.com/djc/rustc-version-rs) | `rustc_version` (0.4.1) |
| [DoumanAsh/xxhash-rust](https://github.com/DoumanAsh/xxhash-rust) | `xxhash-rust` (0.8.19) |
| [dtolnay/anyhow](https://github.com/dtolnay/anyhow) | `anyhow` (1.0.104) |
| [dtolnay/async-trait](https://github.com/dtolnay/async-trait) | `async-trait` (0.1.92) |
| [dtolnay/itoa](https://github.com/dtolnay/itoa) | `itoa` (1.0.18) |
| [dtolnay/path-to-error](https://github.com/dtolnay/path-to-error) | `serde_path_to_error` (0.1.20) |
| [dtolnay/proc-macro2](https://github.com/dtolnay/proc-macro2) | `proc-macro2` (1.0.107) |
| [dtolnay/quote](https://github.com/dtolnay/quote) | `quote` (1.0.47) |
| [dtolnay/rustversion](https://github.com/dtolnay/rustversion) | `rustversion` (1.0.23) |
| [dtolnay/ryu](https://github.com/dtolnay/ryu) | `ryu` (1.0.23) |
| [dtolnay/semver](https://github.com/dtolnay/semver) | `semver` (1.0.28) |
| [dtolnay/syn](https://github.com/dtolnay/syn) | `syn` (2.0.119, 3.0.6, 3.0.8) |
| [dtolnay/thiserror](https://github.com/dtolnay/thiserror) | `thiserror` (2.0.21); `thiserror-impl` (2.0.21) |
| [dtolnay/unicode-ident](https://github.com/dtolnay/unicode-ident) | `unicode-ident` (1.0.26) |
| [dtolnay/zmij](https://github.com/dtolnay/zmij) | `zmij` (1.0.23) |
| [eira-fransham/crunchy](https://github.com/eira-fransham/crunchy) | `crunchy` (0.2.4) |
| [enarx/ciborium](https://github.com/enarx/ciborium) | `ciborium` (0.2.2); `ciborium-io` (0.2.2); `ciborium-ll` (0.2.2) |
| [fitzgen/bumpalo](https://github.com/fitzgen/bumpalo) | `bumpalo` (3.20.3) |
| [fizyk20/generic-array](https://github.com/fizyk20/generic-array) | `generic-array` (0.14.7) |
| [gimli-rs/object](https://github.com/gimli-rs/object) | `object` (0.39.1) |
| [google/zerocopy](https://github.com/google/zerocopy) | `zerocopy` (0.8.59, 0.8.62); `zerocopy-derive` (0.8.59, 0.8.62) |
| [harryfei/which-rs](https://github.com/harryfei/which-rs) | `which` (8.0.6) |
| [hermit-os/hermit-rs](https://github.com/hermit-os/hermit-rs) | `hermit-abi` (0.5.3) |
| [hsivonen/encoding_rs](https://github.com/hsivonen/encoding_rs) | `encoding_rs` (0.8.42, 0.8.44) |
| [hsivonen/idna_adapter](https://github.com/hsivonen/idna_adapter) | `idna_adapter` (1.2.2) |
| [hsivonen/multiversion_no_op](https://github.com/hsivonen/multiversion_no_op) | `multiversion_no_op` (1.0.0) |
| [hsivonen/utf8_iter](https://github.com/hsivonen/utf8_iter) | `utf8_iter` (1.0.4) |
| [hyperium/h2](https://github.com/hyperium/h2) | `h2` (0.4.19, 0.4.20) |
| [hyperium/http](https://github.com/hyperium/http) | `http` (1.5.0) |
| [hyperium/http-body](https://github.com/hyperium/http-body) | `http-body` (1.1.0); `http-body-util` (0.1.5) |
| [hyperium/hyper](https://github.com/hyperium/hyper) | `hyper` (1.11.1, 1.12.0) |
| [hyperium/hyper-util](https://github.com/hyperium/hyper-util) | `hyper-util` (0.1.21) |
| [hyperium/mime](https://github.com/hyperium/mime) | `mime` (0.3.17) |
| [ibraheemdev/matchit](https://github.com/ibraheemdev/matchit) | `matchit` (0.7.3) |
| [indexmap-rs/equivalent](https://github.com/indexmap-rs/equivalent) | `equivalent` (1.0.2) |
| [indexmap-rs/indexmap](https://github.com/indexmap-rs/indexmap) | `indexmap` (2.14.2) |
| [integritychain/fips204](https://github.com/integritychain/fips204) | `fips204` (0.5.2) |
| [japaric/cast.rs](https://github.com/japaric/cast.rs) | `cast` (0.3.0) |
| [jedisct1/rust-siphash](https://github.com/jedisct1/rust-siphash) | `siphasher` (1.0.4) |
| [jeromefroe/lru-rs](https://github.com/jeromefroe/lru-rs) | `lru` (0.18.5) |
| [jhpratt/deranged](https://github.com/jhpratt/deranged) | `deranged` (0.5.8) |
| [jhpratt/num-conv](https://github.com/jhpratt/num-conv) | `num-conv` (0.2.2) |
| [jhpratt/powerfmt](https://github.com/jhpratt/powerfmt) | `powerfmt` (0.2.0, 0.2.1) |
| [katharostech/cfg_aliases](https://github.com/katharostech/cfg_aliases) | `cfg_aliases` (0.2.2) |
| [knurling-rs/defmt](https://github.com/knurling-rs/defmt) | `defmt` (1.1.1); `defmt-macros` (1.1.1); `defmt-parser` (1.0.0) |
| [KokaKiwi/rust-hex](https://github.com/KokaKiwi/rust-hex) | `hex` (0.4.3) |
| [kornelski/rust_urlencoding](https://github.com/kornelski/rust_urlencoding) | `urlencoding` (2.1.3) |
| [krisprice/ipnet](https://github.com/krisprice/ipnet) | `ipnet` (2.12.2) |
| [lambda-fairy/rust-errno](https://github.com/lambda-fairy/rust-errno) | `errno` (0.3.14) |
| [Lokathor/tinyvec](https://github.com/Lokathor/tinyvec) | `tinyvec` (1.13.3) |
| [marshallpierce/rust-base64](https://github.com/marshallpierce/rust-base64) | `base64` (0.22.1, 0.23.1) |
| [matklad/once_cell](https://github.com/matklad/once_cell) | `once_cell` (1.21.4) |
| [MattiasBuelens/wasm-streams](https://github.com/MattiasBuelens/wasm-streams) | `wasm-streams` (0.4.2) |
| [microsoft/windows-rs](https://github.com/microsoft/windows-rs) | `windows-link` (0.2.1); `windows-sys` (0.52.0, 0.61.2); `windows-targets` (0.52.6); `windows_aarch64_gnullvm` (0.52.6); `windows_aarch64_msvc` (0.52.6); `windows_i686_gnu` (0.52.6); `windows_i686_gnullvm` (0.52.6); `windows_i686_msvc` (0.52.6); `windows_x86_64_gnu` (0.52.6); `windows_x86_64_gnullvm` (0.52.6); `windows_x86_64_msvc` (0.52.6) |
| [murarth/assert_matches](https://github.com/murarth/assert_matches) | `assert_matches` (1.5.0) |
| [mvdnes/spin-rs](https://github.com/mvdnes/spin-rs) | `spin` (0.10.1, 0.9.9) |
| [mystor/synstructure](https://github.com/mystor/synstructure) | `synstructure` (0.14.0) |
| [nox/serde_urlencoded](https://github.com/nox/serde_urlencoded) | `serde_urlencoded` (0.7.1) |
| [Nugine/numeric_cast](https://github.com/Nugine/numeric_cast) | `numeric_cast` (0.3.0) |
| [Nugine/outref](https://github.com/Nugine/outref) | `outref` (0.5.2) |
| [Nugine/s3s](https://github.com/Nugine/s3s) | `s3s` (0.17.0); `s3s-multipart` (0.17.0); `s3s-rfc2047` (0.17.0); `s3s-sigv2` (0.17.0); `s3s-sigv4` (0.17.0) |
| [Nugine/simd](https://github.com/Nugine/simd) | `base64-simd` (0.8.0); `hex-simd` (0.8.0); `vsimd` (0.8.0) |
| [Nugine/std-next](https://github.com/Nugine/std-next) | `std-next` (0.1.9) |
| [Nugine/transform-stream](https://github.com/Nugine/transform-stream) | `transform-stream` (0.3.1) |
| [oli-obk/cargo_metadata](https://github.com/oli-obk/cargo_metadata) | `cargo_metadata` (0.23.1) |
| [orlp/foldhash](https://github.com/orlp/foldhash) | `foldhash` (0.2.0) |
| [pacman82/atoi-rs](https://github.com/pacman82/atoi-rs) | `atoi` (3.1.0) |
| [paholg/typenum](https://github.com/paholg/typenum) | `typenum` (1.20.1) |
| [paritytech/nohash-hasher](https://github.com/paritytech/nohash-hasher) | `nohash-hasher` (0.2.0) |
| [plotters-rs/plotters](https://github.com/plotters-rs/plotters) | `plotters` (0.3.7); `plotters-backend` (0.3.7); `plotters-svg` (0.3.7) |
| [polyfill-rs/is_terminal_polyfill](https://github.com/polyfill-rs/is_terminal_polyfill) | `is_terminal_polyfill` (1.70.2) |
| [polyfill-rs/once_cell_polyfill](https://github.com/polyfill-rs/once_cell_polyfill) | `once_cell_polyfill` (1.70.2) |
| [programatik29/axum-server](https://github.com/programatik29/axum-server) | `axum-server` (0.8.0) |
| [pyfisch/httpdate](https://github.com/pyfisch/httpdate) | `httpdate` (1.0.3) |
| [quinn-rs/quinn](https://github.com/quinn-rs/quinn) | `quinn` (0.11.12); `quinn-proto` (0.11.19); `quinn-udp` (0.5.16) |
| [r-efi/r-efi](https://github.com/r-efi/r-efi) | `r-efi` (6.0.0) |
| [Ralith/lru-slab](https://github.com/Ralith/lru-slab) | `lru-slab` (0.1.3) |
| [rapidfuzz/strsim-rs](https://github.com/rapidfuzz/strsim-rs) | `strsim` (0.11.1) |
| [rayon-rs/either](https://github.com/rayon-rs/either) | `either` (1.18.0, 1.19.0) |
| [rayon-rs/rayon](https://github.com/rayon-rs/rayon) | `rayon` (1.12.0); `rayon-core` (1.13.0) |
| [rust-bakery/nom](https://github.com/rust-bakery/nom) | `nom` (8.0.0) |
| [rust-cli/anstyle](https://github.com/rust-cli/anstyle) | `anstream` (1.0.0); `anstyle` (1.0.14); `anstyle-parse` (1.0.0); `anstyle-query` (1.1.5); `anstyle-wincon` (3.0.11); `colorchoice` (1.0.5) |
| [rust-fuzz/arbitrary](https://github.com/rust-fuzz/arbitrary) | `arbitrary` (1.5.0) |
| [rust-fuzz/libfuzzer](https://github.com/rust-fuzz/libfuzzer) | `libfuzzer-sys` (0.4.13) |
| [rust-itertools/itertools](https://github.com/rust-itertools/itertools) | `itertools` (0.10.5) |
| [rust-lang/annotate-snippets-rs](https://github.com/rust-lang/annotate-snippets-rs) | `annotate-snippets` (0.12.16, 0.12.18) |
| [rust-lang/cargo](https://github.com/rust-lang/cargo) | `cargo-platform` (0.3.3) |
| [rust-lang/cc-rs](https://github.com/rust-lang/cc-rs) | `cc` (1.5.1, 1.8.0); `find-msvc-tools` (0.1.14) |
| [rust-lang/cfg-if](https://github.com/rust-lang/cfg-if) | `cfg-if` (1.0.5) |
| [rust-lang/cmake-rs](https://github.com/rust-lang/cmake-rs) | `cmake` (0.1.58) |
| [rust-lang/compiler-builtins](https://github.com/rust-lang/compiler-builtins) | `libm` (0.2.16) |
| [rust-lang/futures-rs](https://github.com/rust-lang/futures-rs) | `futures` (0.3.34); `futures-channel` (0.3.34); `futures-core` (0.3.34); `futures-io` (0.3.34); `futures-macro` (0.3.34); `futures-sink` (0.3.34); `futures-task` (0.3.34); `futures-util` (0.3.34) |
| [rust-lang/hashbrown](https://github.com/rust-lang/hashbrown) | `hashbrown` (0.17.1) |
| [rust-lang/jobserver-rs](https://github.com/rust-lang/jobserver-rs) | `jobserver` (0.1.35) |
| [rust-lang/libc](https://github.com/rust-lang/libc) | `libc` (0.2.189, 0.2.190) |
| [rust-lang/log](https://github.com/rust-lang/log) | `log` (0.4.34) |
| [rust-lang/pkg-config-rs](https://github.com/rust-lang/pkg-config-rs) | `pkg-config` (0.3.34) |
| [rust-lang/regex](https://github.com/rust-lang/regex) | `regex` (1.13.1); `regex-automata` (0.4.18); `regex-syntax` (0.8.11) |
| [rust-lang/rustc-hash](https://github.com/rust-lang/rustc-hash) | `rustc-hash` (2.1.3) |
| [rust-lang/socket2](https://github.com/rust-lang/socket2) | `socket2` (0.6.5) |
| [rust-num/num-traits](https://github.com/rust-num/num-traits) | `num-traits` (0.2.19) |
| [rust-phf/rust-phf](https://github.com/rust-phf/rust-phf) | `phf` (0.14.0); `phf_shared` (0.14.0) |
| [rust-random/getrandom](https://github.com/rust-random/getrandom) | `getrandom` (0.1.16, 0.2.17, 0.4.3) |
| [rust-random/rand](https://github.com/rust-random/rand) | `rand` (0.10.3, 0.7.3, 0.8.8); `rand_chacha` (0.2.2, 0.3.1); `rand_core` (0.5.1, 0.6.4); `rand_hc` (0.2.0) |
| [rust-random/rand_core](https://github.com/rust-random/rand_core) | `rand_core` (0.10.1) |
| [rust-random/rngs](https://github.com/rust-random/rngs) | `rand_pcg` (0.10.2) |
| [RustCrypto/AEADs](https://github.com/RustCrypto/AEADs) | `chacha20poly1305` (0.10.1) |
| [RustCrypto/formats](https://github.com/RustCrypto/formats) | `base64ct` (1.8.3); `const-oid` (0.10.2) |
| [RustCrypto/hashes](https://github.com/RustCrypto/hashes) | `blake2` (0.10.6); `md-5` (0.11.0); `sha1` (0.11.0); `sha2` (0.11.0); `sha3` (0.10.9) |
| [RustCrypto/hybrid-array](https://github.com/RustCrypto/hybrid-array) | `hybrid-array` (0.4.15) |
| [RustCrypto/MACs](https://github.com/RustCrypto/MACs) | `hmac` (0.13.0) |
| [RustCrypto/password-hashes](https://github.com/RustCrypto/password-hashes) | `argon2` (0.5.3) |
| [RustCrypto/sponges](https://github.com/RustCrypto/sponges) | `keccak` (0.1.6) |
| [RustCrypto/stream-ciphers](https://github.com/RustCrypto/stream-ciphers) | `chacha20` (0.10.2, 0.9.1) |
| [RustCrypto/traits](https://github.com/RustCrypto/traits) | `aead` (0.5.2); `cipher` (0.4.4); `crypto-common` (0.1.7, 0.2.2); `digest` (0.10.7, 0.11.3); `password-hash` (0.5.0); `universal-hash` (0.5.1) |
| [RustCrypto/universal-hashes](https://github.com/RustCrypto/universal-hashes) | `poly1305` (0.8.0) |
| [RustCrypto/utils](https://github.com/RustCrypto/utils) | `block-buffer` (0.10.4, 0.12.1); `cmov` (0.5.4); `cpufeatures` (0.2.17, 0.3.1); `ctutils` (0.4.4, 0.4.9); `inout` (0.1.4); `opaque-debug` (0.3.1); `zeroize` (1.9.0, 1.9.1); `zeroize_derive` (1.5.0) |
| [rusticstuff/simdutf8](https://github.com/rusticstuff/simdutf8) | `simdutf8` (0.1.5) |
| [rustls/hyper-rustls](https://github.com/rustls/hyper-rustls) | `hyper-rustls` (0.27.10) |
| [rustls/pki-types](https://github.com/rustls/pki-types) | `rustls-pki-types` (1.15.1) |
| [rustls/rustls](https://github.com/rustls/rustls) | `rustls` (0.23.46) |
| [rustls/tokio-rustls](https://github.com/rustls/tokio-rustls) | `tokio-rustls` (0.26.5, 0.26.6) |
| [rustls/webpki](https://github.com/rustls/webpki) | `rustls-webpki` (0.103.16, 0.103.17) |
| [rustls/webpki-roots](https://github.com/rustls/webpki-roots) | `webpki-roots` (1.0.10, 1.0.12) |
| [seanmonstar/httparse](https://github.com/seanmonstar/httparse) | `httparse` (1.10.1) |
| [seanmonstar/reqwest](https://github.com/seanmonstar/reqwest) | `reqwest` (0.12.28) |
| [seanmonstar/try-lock](https://github.com/seanmonstar/try-lock) | `try-lock` (0.2.5) |
| [seanmonstar/want](https://github.com/seanmonstar/want) | `want` (0.3.1, 0.3.2) |
| [sebasmagri/env_logger](https://github.com/sebasmagri/env_logger) | `env_logger` (0.7.1) |
| [serde-rs/json](https://github.com/serde-rs/json) | `serde_json` (1.0.157) |
| [serde-rs/serde](https://github.com/serde-rs/serde) | `serde` (1.0.230); `serde_core` (1.0.230); `serde_derive` (1.0.230) |
| [SergioBenitez/proc-macro2-diagnostics](https://github.com/SergioBenitez/proc-macro2-diagnostics) | `proc-macro2-diagnostics` (0.10.1) |
| [SergioBenitez/version_check](https://github.com/SergioBenitez/version_check) | `version_check` (0.9.5) |
| [servo/rust-fnv](https://github.com/servo/rust-fnv) | `fnv` (1.0.7) |
| [servo/rust-smallvec](https://github.com/servo/rust-smallvec) | `smallvec` (1.16.2, 1.16.3) |
| [servo/rust-url](https://github.com/servo/rust-url) | `form_urlencoded` (1.2.3); `idna` (1.1.0); `percent-encoding` (2.3.2); `url` (2.5.9) |
| [smol-rs/atomic-waker](https://github.com/smol-rs/atomic-waker) | `atomic-waker` (1.1.2) |
| [spool-labs/clay](https://github.com/spool-labs/clay) | `clay-codes` (0.2.2, 0.2.3) |
| [spool-labs/reed-solomon](https://github.com/spool-labs/reed-solomon) | `tape-reed-solomon` (0.2.4) |
| [srijs/rust-crc32fast](https://github.com/srijs/rust-crc32fast) | `crc32fast` (1.5.2) |
| [statrs-dev/statrs](https://github.com/statrs-dev/statrs) | `statrs` (0.18.0) |
| [storyyeller/stable_deref_trait](https://github.com/storyyeller/stable_deref_trait) | `stable_deref_trait` (1.2.1) |
| [sunfishcode/is-terminal](https://github.com/sunfishcode/is-terminal) | `is-terminal` (0.4.17) |
| [tafia/quick-xml](https://github.com/tafia/quick-xml) | `quick-xml` (0.42.0) |
| [taiki-e/pin-project-lite](https://github.com/taiki-e/pin-project-lite) | `pin-project-lite` (0.2.19) |
| [taiki-e/portable-atomic](https://github.com/taiki-e/portable-atomic) | `portable-atomic` (1.15.0) |
| [taiki-e/portable-atomic-util](https://github.com/taiki-e/portable-atomic-util) | `portable-atomic-util` (0.2.8) |
| [thomcc/core_detect](https://github.com/thomcc/core_detect) | `core_detect` (1.0.0) |
| [time-rs/time](https://github.com/time-rs/time) | `time` (0.3.55); `time-core` (0.1.9); `time-macros` (0.2.32) |
| [tokio-rs/axum](https://github.com/tokio-rs/axum) | `axum` (0.7.9); `axum-core` (0.4.5) |
| [tokio-rs/bytes](https://github.com/tokio-rs/bytes) | `bytes` (1.12.1) |
| [tokio-rs/mio](https://github.com/tokio-rs/mio) | `mio` (1.2.3, 1.2.4) |
| [tokio-rs/slab](https://github.com/tokio-rs/slab) | `slab` (0.4.12) |
| [tokio-rs/tokio](https://github.com/tokio-rs/tokio) | `tokio` (1.53.3, 1.54.1); `tokio-macros` (2.7.2); `tokio-util` (0.7.19, 0.7.20) |
| [tokio-rs/tracing](https://github.com/tokio-rs/tracing) | `tracing` (0.1.44); `tracing-attributes` (0.1.31); `tracing-core` (0.1.36) |
| [tower-rs/tower](https://github.com/tower-rs/tower) | `tower` (0.5.3); `tower-layer` (0.3.3); `tower-service` (0.3.3) |
| [tower-rs/tower-http](https://github.com/tower-rs/tower-http) | `tower-http` (0.6.11) |
| [unicode-org/icu4x](https://github.com/unicode-org/icu4x) | `icu_collections` (2.3.0); `icu_locale_core` (2.3.0); `icu_normalizer` (2.3.0); `icu_normalizer_data` (2.3.0); `icu_properties` (2.3.0); `icu_properties_data` (2.3.0); `icu_provider` (2.3.1); `litemap` (0.8.3); `potential_utf` (0.1.6); `tinystr` (0.8.4); `writeable` (0.6.4); `yoke` (0.8.3); `yoke-derive` (0.8.4); `zerofrom` (0.1.8); `zerofrom-derive` (0.1.8); `zerotrie` (0.2.5); `zerovec` (0.11.8); `zerovec-derive` (0.11.6) |
| [unicode-rs/unicode-width](https://github.com/unicode-rs/unicode-width) | `unicode-width` (0.2.2, 0.2.3) |
| [uuid-rs/uuid](https://github.com/uuid-rs/uuid) | `uuid` (1.26.1, 1.28.0) |
| [VoidStarKat/half-rs](https://github.com/VoidStarKat/half-rs) | `half` (2.7.1) |
| [vorner/arc-swap](https://github.com/vorner/arc-swap) | `arc-swap` (1.9.2) |
| [vorner/signal-hook](https://github.com/vorner/signal-hook) | `signal-hook-registry` (1.4.8) |
| [wasm-bindgen/wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen) | `js-sys` (0.3.106); `wasm-bindgen` (0.2.129); `wasm-bindgen-futures` (0.4.79); `wasm-bindgen-macro` (0.2.129); `wasm-bindgen-macro-support` (0.2.129); `wasm-bindgen-shared` (0.2.129); `web-sys` (0.3.106) |
| [webdesus/fs_extra](https://github.com/webdesus/fs_extra) | `fs_extra` (1.3.0) |
| [withoutboats/heck](https://github.com/withoutboats/heck) | `heck` (0.5.0) |
| [yaahc/displaydoc](https://github.com/yaahc/displaydoc) | `displaydoc` (0.2.7) |
| [zrzka/anes-rs](https://github.com/zrzka/anes-rs) | `anes` (0.1.6) |
| [gitlab.com/kornelski/dunce](https://gitlab.com/kornelski/dunce) | `dunce` (1.0.5) |
| [gitlab.redox-os.org/redox-os/syscall](https://gitlab.redox-os.org/redox-os/syscall) | `redox_syscall` (0.5.18) |
| [hg.sr.ht/~icefox/oorandom](https://hg.sr.ht/~icefox/oorandom) | `oorandom` (11.1.5) |
