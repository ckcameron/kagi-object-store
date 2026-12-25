#!/bin/sh
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# Run only inside the Debian Trixie build/runtime stages, never on the host.
set -eu
profile=${1:?profile required}
stage=${2:?stage required}
case "$profile" in full|portable) ;; *) echo "Unknown Kagi build profile: $profile" >&2; exit 2;; esac
case "$stage" in build|runtime) ;; *) exit 2;; esac
export DEBIAN_FRONTEND=noninteractive
if [ "$profile" = full ]; then
    test "$(dpkg --print-architecture)" = amd64 || { echo 'Full acceleration image requires linux/amd64.' >&2; exit 2; }
    # CUDA is packaged in Debian's non-free component. No host kernel drivers.
    sed -i 's/^Components: main$/Components: main contrib non-free non-free-firmware/' /etc/apt/sources.list.d/debian.sources
fi
apt-get update
if [ "$stage" = build ]; then
    apt-get install -y --no-install-recommends build-essential cmake git pkg-config perl
    if [ "$profile" = full ]; then
        apt-get install -y --no-install-recommends nvidia-cuda-toolkit gcc-13 g++-13 hipcc libamdhip64-dev ocl-icd-opencl-dev python3
        # AOCL-LibMem: build a pinned source revision with dynamic dispatch and
        # strict bounds, never specialize to the CI runner's processor.
        git clone --depth 1 --branch 5.3.2 https://github.com/amd/aocl-libmem.git /tmp/aocl-libmem
        test "$(git -C /tmp/aocl-libmem rev-parse HEAD)" = 876f5c1738d2bf681a52d2e595e16f24187be552
        cmake -S /tmp/aocl-libmem -B /tmp/aocl-build -DCMAKE_C_COMPILER=gcc -DCMAKE_LIBRARY_OUTPUT_DIRECTORY=/tmp/aocl-build/lib -DALMEM_DYN_DISPATCH=Y -DALMEM_STRICT_BOUNDS=Y
        cmake --build /tmp/aocl-build --parallel 2 --target aocl-libmem
        mkdir -p /opt/kagi/lib /opt/kagi/licenses/aocl-libmem
        cp -a /tmp/aocl-build/lib/libaocl-libmem.so* /opt/kagi/lib/
        cp /tmp/aocl-libmem/LICENSE.txt /tmp/aocl-libmem/NOTICES /opt/kagi/licenses/aocl-libmem/
        rm -rf /tmp/aocl-libmem /tmp/aocl-build
    fi
    mkdir -p /opt/kagi/lib /opt/kagi/licenses
else
    apt-get install -y --no-install-recommends ca-certificates libstdc++6 libgcc-s1 libtbb12 libisal2
    if [ "$profile" = full ]; then
        # Debian declares these ICD packages mutually incompatible. Mesa
        # Rusticl supports Intel Iris and AMD RadeonSI; ROCm is an opt-in
        # alternative for AMD-only OpenCL. HIP is retained with either ICD.
        case "${KAGI_OPENCL_ICD:-mesa}" in
            mesa) opencl_icd=mesa-opencl-icd ;;
            rocm) opencl_icd=rocm-opencl-icd ;;
            *) echo "KAGI_OPENCL_ICD must be mesa or rocm" >&2; exit 2 ;;
        esac
        apt-get install -y --no-install-recommends libcudart12 libamdhip64-5 ocl-icd-libopencl1 "$opencl_icd" curl gnupg
        # Install the runtime (not the entire oneAPI development toolkit).
        curl -fsSL https://apt.repos.intel.com/intel-gpg-keys/GPG-PUB-KEY-INTEL-SW-PRODUCTS.PUB -o /tmp/intel-oneapi-key
        keyhome=$(mktemp -d)
        gpg --batch --homedir "$keyhome" --import /tmp/intel-oneapi-key
        fingerprint=E9BF0AFC46D6E8B7DA5882F1BAC6F0C353D04109
        gpg --batch --homedir "$keyhome" --export "$fingerprint" > /usr/share/keyrings/oneapi-archive-keyring.gpg
        test -s /usr/share/keyrings/oneapi-archive-keyring.gpg
        rm -rf "$keyhome" /tmp/intel-oneapi-key
        echo 'deb [arch=amd64 signed-by=/usr/share/keyrings/oneapi-archive-keyring.gpg] https://apt.repos.intel.com/oneapi all main' > /etc/apt/sources.list.d/oneapi.list
        apt-get update
        apt-get install -y --no-install-recommends intel-oneapi-ipp
        # Vendor packages use /opt; register their actual library directories.
        find /opt/intel/oneapi -name 'libipps.so*' -o -name 'libtbb.so.12' -o -name 'libiomp5.so' | xargs -r -n1 dirname | sort -u > /etc/ld.so.conf.d/kagi-oneapi.conf
        grep -q '/ipp/' /etc/ld.so.conf.d/kagi-oneapi.conf
    fi
    mkdir -p /opt/kagi/lib
    echo '/opt/kagi/lib' > /etc/ld.so.conf.d/kagi.conf
    ldconfig
fi
rm -rf /var/lib/apt/lists/*
