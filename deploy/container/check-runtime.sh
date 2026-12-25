#!/bin/sh
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
# ldd alone exits zero for some unresolved dependencies. Fail on the diagnostic
# as well as the command status; --help proves that the actual loader starts.
set -eu
profile=${1:?profile required}; shift
check_dynamic() {
    linkage=$(ldd "$1")
    printf '%s\n%s\n' "$1" "$linkage"
    if printf '%s\n' "$linkage" | grep -q 'not found'; then
        echo "Missing shared library: $1" >&2
        exit 1
    fi
}
for binary in "$@"; do
    check_dynamic "$binary"
    "$binary" --help >/dev/null
done
# dlopen providers do not appear in Kagi's ELF DT_NEEDED; check them separately.
for library in libtbb.so.12 libisal.so.2; do
    path=$(ldconfig -p | awk -v name="$library" '$1 == name && !found {print $NF; found=1}')
    test -n "$path" || { echo "Missing $library" >&2; exit 1; }
    check_dynamic "$path"
done
if [ "$profile" = full ]; then
    for library in libcudart.so.12 libamdhip64.so.5 libOpenCL.so.1 libipps.so.12; do
        path=$(ldconfig -p | awk -v name="$library" '$1 == name && !found {print $NF; found=1}')
        test -n "$path" || { echo "Missing $library" >&2; exit 1; }
        check_dynamic "$path"
    done
    case "${KAGI_OPENCL_ICD:-mesa}" in
        mesa)
            test -r /etc/OpenCL/vendors/rusticl.icd
            check_dynamic /usr/lib/x86_64-linux-gnu/libRusticlOpenCL.so.1 ;;
        rocm)
            test -r /etc/OpenCL/vendors/amdocl64.icd
            check_dynamic /usr/lib/x86_64-linux-gnu/libamdocl64.so ;;
        *) exit 2 ;;
    esac
    check_dynamic /opt/kagi/lib/libaocl-libmem.so
fi
