#!/usr/bin/env bash
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
set -euo pipefail
umask 077
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "${1:?pass the checkout path}" && pwd)"
BIN_DIR="${BIN_DIR:?set BIN_DIR to the portable release binaries}"
OUT=$(mktemp -d "$PWD/kagi-benchmark-output.XXXXXX")
WORK=$(mktemp -d)
STATE="$WORK/native"
cleanup() {
  if [[ -f "$STATE/processes.json" ]]; then
    python3 - "$STATE/processes.json" <<'PY'
import json, os, signal, sys, time
from pathlib import Path
pids=list(json.load(open(sys.argv[1])).values())
for pid in pids:
    try: os.kill(pid,signal.SIGTERM)
    except ProcessLookupError: pass
for pid in pids:
    for _ in range(50):
        stat=Path(f"/proc/{pid}/stat")
        if not stat.exists() or stat.read_text().split(") ",1)[1].startswith("Z"): break
        time.sleep(.1)
    else:
        try: os.kill(pid,signal.SIGKILL)
        except ProcessLookupError: pass
PY
  fi
  rm -rf -- "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
DEPS=$(python3 -c 'import pathlib,blake3;print(pathlib.Path(blake3.__file__).resolve().parent.parent)')
"$BIN_DIR/kagi-config" --config "$HERE/topology.json" --output "$WORK/plan.yaml" --join-key-output "$WORK/admission.key" --run-mode full --trials 500 --candidates 4 --rare-trials 500 --finalists 1 --time-trials 100 --horizon-years 1 --ais-rounds 1 --mc-backend cpu > "$WORK/planner.stdout"
python3 "$HERE/../console/start_native.py" --repo "$REPO" --binary "$BIN_DIR/kagi-cluster-host" --planner "$WORK/plan.yaml" --state "$STATE" --capacity-mib 256 --blake3-path "$DEPS"
mapfile -t endpoints < <(python3 -c 'import json,sys; print("\n".join(json.load(open(sys.argv[1]))["endpoints"].values()))' "$STATE/capture-endpoints.json")
cmd=(python3 "$HERE/kagi-bench-capture.py" --disposable-demo --ca "$STATE/ca.pem" --profile extended --topology "$HERE/topology.json" --output "$OUT/benchmark.json")
for endpoint in "${endpoints[@]}"; do cmd+=(--endpoint "$endpoint"); done
"${cmd[@]}"
python3 "$HERE/render-kagi-bench.py" "$OUT/benchmark.json" "$OUT/benchmark.gif"
printf 'Finished; verified benchmark results: %s\n' "$OUT"
